//! `mwri-drop` — desktop CLI for sending and receiving very large files
//! across the local network.
//!
//! This binary is deliberately thin: argument parsing, progress rendering,
//! and the two user-facing confirmations. Everything that touches the wire
//! lives in `mwri_drop_core`, which is also what the Android app uses — so
//! the CLI and the phone cannot drift apart.

use std::io::{IsTerminal, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};

mod gui;
use mwri_drop_core::discovery;
use mwri_drop_core::error::Error;
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{
    self, Progress, ReceiveConfig, SendConfig, Transport, DEFAULT_STREAMS,
};
use tokio::net::TcpListener;

#[derive(Parser, Debug)]
#[command(
    name = "mwri-drop",
    // Release assets carry the target triple in their filename so the download
    // table is unambiguous, but help text should not inherit that: a user who
    // kept the long name would see
    // `Usage: mwri-drop-x86_64-pc-windows-msvc.exe <COMMAND>`.
    bin_name = "mwri-drop",
    version,
    about = "Transfer very large files device-to-device over the local network",
    long_about = None,
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Receive files from a sender on the same network.
    ///
    /// Stays listening after each transfer (same pairing code) until interrupted.
    Receive(ReceiveArgs),
    /// Send files to a receiver on the same network.
    Send(SendArgs),
    /// Open the graphical interface in your browser.
    Gui(GuiArgs),
}

#[derive(Args, Debug)]
struct CommonArgs {
    /// Emit machine-readable JSON instead of human output.
    #[arg(long, global = false)]
    json: bool,

    /// Parallel data streams.
    #[arg(long, default_value_t = DEFAULT_STREAMS)]
    streams: usize,

    /// Transport to use. QUIC is not the default: it has not won on real Wi-Fi.
    #[arg(long, default_value = "tcp")]
    transport: String,
}

#[derive(Args, Debug)]
struct ReceiveArgs {
    /// Directory to write into (created if missing).
    #[arg(long, short)]
    out: Option<PathBuf>,

    /// Accept the transfer without the interactive confirmation.
    #[arg(long, short = 'y')]
    yes: bool,

    /// TCP port to listen on.
    #[arg(long, default_value_t = mwri_drop_core::DEFAULT_PORT)]
    port: u16,

    #[command(flatten)]
    common: CommonArgs,
}

#[derive(Args, Debug)]
struct SendArgs {
    /// Files or directories to send.
    #[arg(required = true)]
    paths: Vec<PathBuf>,

    /// Receiver address, host:port. Skips mDNS discovery.
    #[arg(long)]
    to: Option<String>,

    /// Pairing code shown on the receiver. Prompted for if omitted.
    #[arg(long)]
    code: Option<String>,

    /// Follow symlinks instead of skipping them.
    #[arg(long)]
    follow_symlinks: bool,

    #[command(flatten)]
    common: CommonArgs,
}

#[derive(Args, Debug)]
struct GuiArgs {
    /// Do not open the browser automatically; just print the URL.
    #[arg(long)]
    no_open: bool,
}

fn parse_transport(s: &str) -> Result<Transport, String> {
    s.parse::<Transport>()
}

/// Shown when the binary is started with no arguments at all.
///
/// Kept in one place, and asserted by a unit test, because it is the first thing
/// a Windows user sees: double-clicking `mwri-drop.exe` starts a console that
/// disappears the moment the process exits, so a stack of clap's usage error on
/// stderr is read by nobody.
const GETTING_STARTED: &str = "\
mwri-drop - transfer very large files between devices on the same network.

  Receive   mwri-drop receive --out ./
            prints an address, a 6-digit pairing code and a QR code

  Send      mwri-drop send ./movie.mkv --to 192.168.1.42:47820
            asks for the pairing code the receiver printed

Both devices must be on the same Wi-Fi network.
Run \"mwri-drop --help\" for every flag, or \"mwri-drop receive --help\" and
\"mwri-drop send --help\" for one side at a time.
";

/// The "double-clicked the exe" path.
///
/// Writes to **stdout**, not stderr: this is the requested information, not an
/// error. When stdout is a terminal, wait for Enter so the console window stays
/// open long enough to read; when it is a pipe or a file there is nobody to
/// wait for, so exit immediately (and exit 0 either way).
fn getting_started() -> ExitCode {
    println!("{GETTING_STARTED}");

    let mut stdout = std::io::stdout();
    if stdout.is_terminal() {
        println!("Press Enter to exit...");
        let _ = stdout.flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    // Anything at all - including `--help` and a usage error - is clap's job
    // and must keep its own exit codes. Only the bare invocation is special.
    // Double-clicking the binary is a request for the window, not for a wall of
    // help text: this is a desktop app that also happens to have a CLI.
    if std::env::args_os().len() == 1 {
        return match gui::run(true) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                // No display, no browser, or a locked-down machine: fall back to
                // the text so the tool is never unusable.
                eprintln!("mwri-drop: could not open the interface: {e}");
                getting_started()
            }
        };
    }

    let cli = Cli::parse();

    // The GUI blocks on its own runtime for the life of the process, so it must
    // be entered before the CLI's runtime exists: building one runtime inside
    // another panics with "Cannot start a runtime from within a runtime".
    if let Command::Gui(a) = cli.command {
        return match gui::run(!a.no_open) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("mwri-drop: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("mwri-drop: cannot start async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };

    let outcome = rt.block_on(async move {
        match cli.command {
            Command::Receive(a) => run_receive(a).await,
            Command::Send(a) => run_send(a).await,
            // Handled above, before the runtime exists.
            Command::Gui(_) => Ok(()),
        }
    });

    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mwri-drop: {e}");
            ExitCode::FAILURE
        }
    }
}

// --------------------------------------------------------------- receive

async fn run_receive(args: ReceiveArgs) -> Result<(), Error> {
    let transport = parse_transport(&args.common.transport).map_err(Error::Other)?;

    let out_dir = args.out.unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&out_dir).map_err(|e| Error::IoAt {
        path: out_dir.clone(),
        source: e,
    })?;

    let code = PairingCode::generate();

    // Both transports bind first so the advertised address is real before the
    // user is shown a code they might read out to someone.
    let bind_addr = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), args.port);
    let (tcp_listener, quic_endpoint, bound_port) = match transport {
        Transport::Tcp => {
            let l = TcpListener::bind(bind_addr).await.map_err(|e| {
                Error::Other(format!(
                    "cannot listen on port {}: {e}\n\
                     Another mwri-drop may already be running, or the port is taken.",
                    args.port
                ))
            })?;
            let p = l.local_addr().map_err(Error::Io)?.port();
            (Some(l), None, p)
        }
        Transport::Quic => {
            let r = mwri_drop_core::quic::bind(bind_addr).map_err(|e| {
                Error::Other(format!(
                    "cannot bind QUIC on port {}: {e}\n\
                     Another mwri-drop may already be running, or the port is taken.",
                    args.port
                ))
            })?;
            let p = r.local_addr().port();
            (None, Some(r), p)
        }
    };

    let advertiser = match discovery::advertise(bound_port, &device_name()) {
        Ok(a) => Some(a),
        Err(e) => {
            eprintln!("warning: mDNS advertisement failed ({e}); use --to or the QR code");
            None
        }
    };

    let lan_ip = local_ip().unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let addr = SocketAddr::new(lan_ip, bound_port);

    if args.common.json {
        let info = serde_json::json!({
            "event": "ready",
            "address": addr.to_string(),
            "port": bound_port,
            "qr_payload": discovery::qr_payload(addr, code.as_str()),
        });
        println!("{info}");
    } else {
        print_ready(addr, &code);
    }

    let out_for_confirm = out_dir.clone();
    let auto_yes = args.yes;
    let json = args.common.json;

    let cfg = ReceiveConfig {
        code,
        out_dir: out_dir.clone(),
        streams: args.common.streams.max(1),
        deadline: Duration::from_secs(120),
        auto_accept: auto_yes,
        device_name: device_name(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };

    let confirm = move |manifest: &transfer::ManifestMsg| {
        if auto_yes {
            return true;
        }
        confirm_transfer(manifest, &out_for_confirm, json)
    };
    let print_report = move |result: Result<transfer::ReceiveReport, Error>| match result {
        Ok(report) => report_received(&report, json),
        Err(e) => {
            // A failed transfer does not end the receiver: the sender may have
            // been the wrong one, or its destination problem may be fixable.
            if json {
                println!(
                    "{}",
                    serde_json::json!({"event": "error", "message": e.to_string()})
                );
            } else {
                eprintln!("mwri-drop: {e}");
                println!();
                println!("Ready for the next transfer... (Ctrl-C to stop)");
            }
        }
    };

    // Serve until the process is interrupted. `advertiser` stays alive for the
    // whole lifetime of the process on purpose: a receiver that stops answering
    // mDNS after one transfer is invisible to the second sender.
    match (tcp_listener, quic_endpoint) {
        (Some(listener), _) => transfer::receive_loop(listener, cfg, confirm, print_report).await?,
        (_, Some(endpoint)) => {
            mwri_drop_core::quic::receive_loop(endpoint, cfg, confirm, print_report).await?
        }
        _ => {
            return Err(Error::Other(
                "internal error: no endpoint bound for the chosen transport".into(),
            ))
        }
    }

    if let Some(a) = advertiser {
        a.shutdown();
    }
    Ok(())
}

/// Print what a completed transfer produced, in either output mode.
fn report_received(report: &transfer::ReceiveReport, json: bool) {
    if json {
        let files: Vec<_> = report
            .files
            .iter()
            .map(|f| {
                serde_json::json!({
                    "rel_path": f.rel_path,
                    "final_path": f.final_path.display().to_string(),
                    "renamed_from": f.renamed_from,
                    "rename_reason": f.rename_reason,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "event": "complete",
                "bytes_received": report.bytes_received,
                "files": files,
            })
        );
        return;
    }

    println!(
        "\nTransfer complete: {} file(s), {}",
        report.files.len(),
        human_bytes(report.bytes_received)
    );
    for f in &report.files {
        if let Some(from) = &f.renamed_from {
            println!(
                "  renamed {} -> {} ({})",
                from,
                f.final_path.display(),
                f.rename_reason.as_deref().unwrap_or("collision")
            );
        } else {
            println!("  {}", f.final_path.display());
        }
    }
    println!();
    println!("Ready for the next transfer... (Ctrl-C to stop)");
}

fn print_ready(addr: SocketAddr, code: &PairingCode) {
    println!("mwri-drop receiver");
    println!("  address: {}", addr);
    println!("  pairing code: {}", code.as_str());
    println!();
    if let Ok(qr) = discovery::qr_to_string(&discovery::qr_payload(addr, code.as_str())) {
        println!("{qr}");
    }
    println!("Waiting for a sender on this network...");
    println!("(Ctrl-C to stop)");
    println!();
}

fn confirm_transfer(
    manifest: &transfer::ManifestMsg,
    out_dir: &std::path::Path,
    json: bool,
) -> bool {
    let total: u64 = manifest.files.iter().map(|f| f.size).sum();
    if json {
        // In JSON mode we cannot prompt; refusing is the safe default.
        println!(
            "{}",
            serde_json::json!({
                "event": "confirm_required",
                "files": manifest.files.len(),
                "bytes": total,
                "hint": "re-run with --yes to accept unattended",
            })
        );
        return false;
    }

    println!("Incoming transfer:");
    for f in &manifest.files {
        println!("  {:>12}  {}", human_bytes(f.size), f.rel_path);
    }
    println!(
        "  {:>12}  total ({} files)",
        human_bytes(total),
        manifest.files.len()
    );
    println!("Destination: {}", out_dir.display());
    print!("Accept? [y/N] ");
    let _ = std::io::stdout().flush();

    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

// ------------------------------------------------------------------ send

async fn run_send(args: SendArgs) -> Result<(), Error> {
    let transport = parse_transport(&args.common.transport).map_err(Error::Other)?;

    let mut warns: Vec<String> = Vec::new();
    let files =
        transfer::collect_sources(&args.paths, args.follow_symlinks, &mut |w| warns.push(w))?;
    for w in &warns {
        eprintln!("warning: {w}");
    }
    if files.is_empty() {
        return Err(Error::Other(
            "nothing to send: no files found in the given paths".into(),
        ));
    }

    let total: u64 = files.iter().map(|f| f.size).sum();
    if !args.common.json {
        println!(
            "Sending {} file(s), {} total",
            files.len(),
            human_bytes(total)
        );
    }

    let addr = resolve_target(&args, args.common.json).await?;

    let code_str = match args.code {
        Some(c) => c,
        None => prompt_code()?,
    };
    let code = PairingCode::parse(&code_str)?;

    let cfg = SendConfig {
        code,
        streams: args.common.streams.max(1),
        deadline: Duration::from_secs(60),
        device_name: device_name(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    };

    let progress = Progress::new(total, files.len() as u64);
    let show_progress = !args.common.json;
    let ticker = if show_progress {
        Some(spawn_progress_ticker(Arc::clone(&progress)))
    } else {
        None
    };

    let started = std::time::Instant::now();
    let result = if transport == Transport::Quic {
        mwri_drop_core::quic::send_to(addr, files.clone(), cfg, Arc::clone(&progress)).await
    } else {
        transfer::send_to(addr, files.clone(), cfg, Arc::clone(&progress)).await
    };

    if let Some(t) = ticker {
        t.abort();
    }

    let report = result?;
    let elapsed = started.elapsed();

    if args.common.json {
        let out = serde_json::json!({
            "event": "complete",
            "bytes_sent": report.bytes_sent,
            "seconds": elapsed.as_secs_f64(),
            "files": report.files.iter().map(|f| serde_json::json!({
                "rel_path": f.rel_path,
                "final_name": f.final_name,
            })).collect::<Vec<_>>(),
        });
        println!("{out}");
    } else {
        let secs = elapsed.as_secs_f64().max(0.001);
        println!(
            "\nDone: {} in {:.1}s ({}/s)",
            human_bytes(report.bytes_sent),
            secs,
            human_bytes((report.bytes_sent as f64 / secs) as u64)
        );
        for f in &report.files {
            if f.final_name != f.rel_path {
                println!("  {} -> saved as {}", f.rel_path, f.final_name);
            } else {
                println!("  {}", f.rel_path);
            }
        }
    }

    Ok(())
}

async fn resolve_target(args: &SendArgs, json: bool) -> Result<SocketAddr, Error> {
    if let Some(to) = &args.to {
        return parse_addr(to);
    }

    if !json {
        println!("Looking for receivers on this network (mDNS)...");
    }
    let peers = discovery::discover(Duration::from_secs(5))?;

    match peers.len() {
        0 => Err(Error::Other(
            "no receiver found via mDNS.\n\
             Start `mwri-drop receive` on the other device, scan its QR code, \
             or pass --to <host:port>."
                .into(),
        )),
        1 => {
            if !json {
                println!(
                    "Found: {} at {} ({} {})",
                    peers[0].name, peers[0].addr, peers[0].platform, peers[0].version
                );
            }
            Ok(peers[0].addr)
        }
        _ => {
            if json {
                let list: Vec<_> = peers
                    .iter()
                    .map(|p| serde_json::json!({"name": p.name, "address": p.addr.to_string()}))
                    .collect();
                println!(
                    "{}",
                    serde_json::json!({"event": "ambiguous_targets", "peers": list})
                );
                return Err(Error::Other(
                    "several receivers found; pass --to to pick one".into(),
                ));
            }
            println!("Several receivers found:");
            for (i, p) in peers.iter().enumerate() {
                println!("  [{}] {} at {}", i + 1, p.name, p.addr);
            }
            print!("Which one? [1-{}] ", peers.len());
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .map_err(|e| Error::Other(format!("reading choice failed: {e}")))?;
            let idx: usize = line.trim().parse().unwrap_or(0);
            peers
                .get(idx.saturating_sub(1))
                .map(|p| p.addr)
                .ok_or_else(|| Error::Other("invalid choice".into()))
        }
    }
}

fn parse_addr(s: &str) -> Result<SocketAddr, Error> {
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(a);
    }
    // Not a literal `ip:port`. Two quite different things can be wrong, and the
    // message must not blame the wrong one: `to_socket_addrs` reports a missing
    // port and a name it cannot resolve with the same opaque "invalid socket
    // address", which tells the user neither what is wrong nor what to type.
    if !s.contains(':') {
        return Err(Error::Other(format!(
            "--to {s:?} has no port.\n\
             Write it as host:port, e.g. --to 192.168.1.42:47820."
        )));
    }
    use std::net::ToSocketAddrs;
    match s.to_socket_addrs() {
        Ok(mut addrs) => addrs
            .next()
            .ok_or_else(|| Error::Other(format!("{s:?} resolved to no address"))),
        Err(e) => Err(Error::Other(format!(
            "cannot resolve the host in {s:?}: {e}\n\
             Check the name, or use the address the receiver printed."
        ))),
    }
}

fn prompt_code() -> Result<String, Error> {
    print!("Pairing code shown on the receiver: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| Error::Other(format!("reading code failed: {e}")))?;
    Ok(line.trim().to_string())
}

fn spawn_progress_ticker(progress: Arc<Progress>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_bytes = 0u64;
        let mut last = std::time::Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let s = progress.snapshot();
            let now = std::time::Instant::now();
            let dt = now.duration_since(last).as_secs_f64().max(0.001);
            let rate = (s.bytes_done.saturating_sub(last_bytes)) as f64 / dt;
            last_bytes = s.bytes_done;
            last = now;

            eprint!(
                "\r  {:>5.1}%  {} / {}  {}/s   ",
                s.fraction() * 100.0,
                human_bytes(s.bytes_done),
                human_bytes(s.bytes_total),
                human_bytes(rate as u64)
            );
            if s.bytes_done >= s.bytes_total && s.bytes_total > 0 {
                eprintln!();
                break;
            }
        }
    })
}

// ---------------------------------------------------------------- helpers

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "mwri-drop".into())
}

fn local_ip() -> Option<IpAddr> {
    local_ip_address::local_ip().ok()
}

fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_bytes_scales() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(1024 * 1024 * 1024), "1.0 GiB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MiB");
    }

    #[test]
    fn parse_addr_accepts_socket_addr() {
        let a = parse_addr("192.168.1.5:47820").unwrap();
        assert_eq!(a.to_string(), "192.168.1.5:47820");
    }

    #[test]
    fn parse_addr_rejects_junk() {
        assert!(parse_addr("not a host").is_err());
    }

    #[test]
    fn parse_addr_without_port_says_so() {
        // The old message ("invalid socket address") blamed address syntax for
        // what is usually a forgotten port, and said nothing actionable.
        let err = parse_addr("not-a-host").unwrap_err().to_string();
        assert!(err.contains("no port"), "unhelpful message: {err}");
        assert!(err.contains("host:port"), "should show the shape: {err}");
    }

    #[test]
    fn getting_started_names_both_subcommands() {
        // This constant is the entire output of a double-clicked exe, so a
        // rename of a subcommand must not silently leave it wrong.
        assert!(GETTING_STARTED.contains("mwri-drop receive"));
        assert!(GETTING_STARTED.contains("mwri-drop send"));
        assert!(GETTING_STARTED.contains("--help"));
        // Windows consoles frequently run a non-UTF-8 code page; a friendly
        // message that renders as mojibake is not friendly.
        assert!(
            GETTING_STARTED.is_ascii(),
            "the getting-started text must stay ASCII"
        );
    }
}
