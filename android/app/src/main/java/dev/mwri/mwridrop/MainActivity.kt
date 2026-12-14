package dev.mwri.mwridrop

import android.Manifest
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Parcelable
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import dev.mwri.mwridrop.transfer.TransferEngine
import dev.mwri.mwridrop.transfer.TransferService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.net.Inet4Address
import kotlin.random.Random

class MainActivity : ComponentActivity() {

    private var pendingShares by mutableStateOf<List<Uri>>(emptyList())

    private val pickFiles = registerForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris -> pendingShares = uris }

    private val askNotifications = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { /* either way, transfers still work; the notification is a nicety */ }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        maybeAskForNotificationPermission()

        // A malformed share intent must never take the process down before the
        // first frame. [sharedStreamUri] and [sharedStreamUris] already degrade
        // to "no shared file"; this is the belt to their braces, because this
        // call runs before `setContent` and a throw here is a window that opens
        // and immediately closes.
        runCatching { absorbShareIntent(intent) }
            .onFailure { Log.w(TAG, "could not read the launch intent: ${it.message}") }

        setContent {
            MaterialTheme {
                AppRoot(
                    initialShares = pendingShares,
                    onPickFiles = { pickFiles.launch(arrayOf("*/*")) },
                    onShareConsumed = { pendingShares = emptyList() },
                )
            }
        }
    }

    /**
     * A transfer survives activity recreation because it runs in the
     * foreground service, not in this activity. Re-creating the activity only
     * re-attaches the UI.
     */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        runCatching { absorbShareIntent(intent) }
            .onFailure { Log.w(TAG, "could not read the share intent: ${it.message}") }
    }

    private fun absorbShareIntent(intent: Intent?) {
        if (intent == null) return
        val uris: List<Uri> = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(sharedStreamUri(intent))
            Intent.ACTION_SEND_MULTIPLE -> sharedStreamUris(intent)
            else -> return
        }
        if (uris.isNotEmpty()) {
            pendingShares = uris
            // The share sheet intent is single-use; clear it so a rotation does
            // not re-open the same files.
            intent.action = null
        }
    }

    /**
     * `Intent.EXTRA_STREAM` as a single [Uri], or null when the extra is missing
     * or holds something else.
     *
     * Android 13 added typed `Class<T>` overloads, but they throw on a
     * mismatched Parcelable just the same, which is why the whole call is
     * guarded: a sender that puts a `File` — or anything else — in
     * `EXTRA_STREAM` must degrade to "no shared file", not to a closed window.
     */
    @Suppress("DEPRECATION")
    private fun sharedStreamUri(intent: Intent): Uri? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            runCatching { intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java) }
                .getOrNull()
        } else {
            intent.getParcelableExtra<Parcelable>(Intent.EXTRA_STREAM) as? Uri
        }

    /**
     * `Intent.EXTRA_STREAM` as a list of [Uri], dropping anything that is not a
     * URI. Same reasoning as [sharedStreamUri]: never throw on a hostile extra.
     */
    @Suppress("DEPRECATION")
    private fun sharedStreamUris(intent: Intent): List<Uri> =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            runCatching {
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
            }.getOrNull().orEmpty()
        } else {
            val raw: List<Parcelable>? =
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
            raw.orEmpty().filterIsInstance<Uri>()
        }

    private fun maybeAskForNotificationPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        val granted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
        if (!granted) askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
    }

    private companion object {
        private const val TAG = "MainActivity"
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AppRoot(
    initialShares: List<Uri>,
    onPickFiles: () -> Unit,
    onShareConsumed: () -> Unit,
) {
    val context = LocalContext.current

    // A share hand-off is only ever consumed by the Send pane, so opening the
    // app from the share sheet has to land there; otherwise the files sit
    // unmentioned on the Receive tab.
    var tab by remember { mutableStateOf(if (initialShares.isEmpty()) 0 else 1) }
    var running by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf("") }

    LaunchedEffect(initialShares) {
        if (initialShares.isNotEmpty()) tab = 1
    }

    // The service is the only thing that knows when a transfer ends, so without
    // this the buttons latch on their first tap: `running` is set by the tap and
    // nothing ever clears it. Registered here rather than inside a pane because
    // panes are swapped on tab change and the flag has to outlive that.
    DisposableEffect(context) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(receiverContext: Context?, broadcast: Intent?) {
                when (broadcast?.getStringExtra(TransferService.EXTRA_STATE)) {
                    TransferService.STATE_RUNNING -> {
                        running = true
                    }

                    TransferService.STATE_DONE -> {
                        running = false
                        status = "Transfer complete."
                    }

                    TransferService.STATE_FAILED -> {
                        running = false
                        status = "Transfer failed. See the notification for details."
                    }

                    TransferService.STATE_CANCELLED -> {
                        running = false
                        status = "Transfer stopped."
                    }
                }
            }
        }
        ContextCompat.registerReceiver(
            context,
            receiver,
            IntentFilter(TransferService.ACTION_STATE),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        onDispose { context.unregisterReceiver(receiver) }
    }

    Scaffold(
        topBar = { TopAppBar(title = { Text("mwri-drop") }) },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            TabRow(selectedTabIndex = tab) {
                Tab(selected = tab == 0, onClick = { tab = 0 }, text = { Text("Receive") })
                Tab(selected = tab == 1, onClick = { tab = 1 }, text = { Text("Send") })
            }
            when (tab) {
                0 -> ReceivePane(
                    running = running,
                    status = status,
                    onStart = {
                        running = true
                        status = "Starting…"
                    },
                )

                else -> SendPane(
                    initialShares = initialShares,
                    running = running,
                    status = status,
                    onPickFiles = onPickFiles,
                    onShareConsumed = onShareConsumed,
                    onStart = {
                        running = true
                        status = "Starting…"
                    },
                )
            }
        }
    }
}

@Composable
private fun ReceivePane(
    running: Boolean,
    status: String,
    onStart: () -> Unit,
) {
    val context = LocalContext.current
    var code by remember { mutableStateOf(randomCode()) }
    var address by remember { mutableStateOf<String?>(null) }
    var qr by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(Unit) {
        val ip = withContext(Dispatchers.IO) { localWifiIpv4(context) }
        if (ip == null) {
            // No Wi-Fi, no reachable address: show the reason instead of a QR
            // code pointing at 0.0.0.0.
            address = null
            qr = null
        } else {
            val endpoint = "$ip:${TransferService.DEFAULT_PORT}"
            address = endpoint
            qr = TransferEngine.qrPayload(endpoint, code)?.let { TransferEngine.qrAscii(it) }
        }
    }

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text("Pairing code", style = MaterialTheme.typography.labelMedium)
        SelectionContainer {
            Text(
                code.chunked(3).joinToString(" "),
                fontSize = 44.sp,
                fontFamily = FontFamily.Monospace,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth(),
            )
        }

        Text("Address", style = MaterialTheme.typography.labelMedium)
        val reachable = address
        if (reachable == null) {
            Text(
                "Not connected to Wi-Fi. Connect to the same network as the other device.",
                style = MaterialTheme.typography.bodyMedium,
            )
        } else {
            Text(reachable, fontFamily = FontFamily.Monospace)
        }

        qr?.let { ascii ->
            Card {
                QrBlock(ascii, Modifier.fillMaxWidth().padding(8.dp))
            }
            Text(
                "Scan this from the desktop app, or type the code above.",
                style = MaterialTheme.typography.bodySmall,
            )
        }

        Spacer(Modifier.height(8.dp))

        if (running || status.isNotBlank()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (running) CircularProgressIndicator(Modifier.height(20.dp))
                Text(if (status.isBlank()) "  Waiting for a sender…" else "  $status")
            }
        }

        Button(
            onClick = {
                onStart()
                TransferService.startReceive(
                    context,
                    TransferService.DEFAULT_PORT,
                    code,
                )
            },
            enabled = !running,
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (running) "Receiving…" else "Start receiving") }

        Text(
            "Files land in Downloads/mwri-drop. Names that are invalid on this device " +
                "are renamed, never dropped.",
            style = MaterialTheme.typography.bodySmall,
        )
    }
}

@Composable
private fun SendPane(
    initialShares: List<Uri>,
    running: Boolean,
    status: String,
    onPickFiles: () -> Unit,
    onShareConsumed: () -> Unit,
    onStart: () -> Unit,
) {
    val context = LocalContext.current
    var code by remember { mutableStateOf("") }
    var address by remember { mutableStateOf("") }
    var picked by remember { mutableStateOf(initialShares) }

    // A share-sheet hand-off pre-fills the file list.
    LaunchedEffect(initialShares) {
        if (initialShares.isNotEmpty()) {
            picked = initialShares
            onShareConsumed()
        }
    }

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        OutlinedTextField(
            value = address,
            onValueChange = { address = it },
            label = { Text("Receiver address (ip:port)") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = code,
            onValueChange = { code = it.filter(Char::isDigit).take(6) },
            label = { Text("Pairing code") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )

        Button(onClick = onPickFiles, modifier = Modifier.fillMaxWidth()) {
            Text(if (picked.isEmpty()) "Choose files" else "${picked.size} file(s) chosen")
        }

        Button(
            onClick = {
                onStart()
                TransferService.startSend(
                    context,
                    address,
                    code,
                    picked.map(Uri::toString),
                )
            },
            enabled = !running && picked.isNotEmpty() && address.isNotBlank() && code.length == 6,
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Send") }

        if (running || status.isNotBlank()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (running) CircularProgressIndicator(Modifier.height(20.dp))
                Text("  $status")
            }
        }
    }
}

/**
 * Draw the core's half-block QR rendering at a size that fits the screen.
 *
 * Each module is drawn as two characters (`██` or `  `), so the widest line has
 * twice as many characters as the code has modules, and a monospace glyph is
 * about 0.6 em wide — those two facts turn "characters per line" into a font
 * size. The line height is twice a glyph width so modules stay square, which is
 * what a scanner expects. Text is kept as text: no QR library, no bitmap.
 */
@Composable
private fun QrBlock(ascii: String, modifier: Modifier = Modifier) {
    BoxWithConstraints(modifier) {
        val columns = ascii.substringBefore('\n').length.coerceAtLeast(1)
        // sp and dp coincide at the default font scale, which this assumes; the
        // 24sp cap keeps a short payload from rendering absurdly large.
        val fontSize = (maxWidth.value / (columns * MONO_CHAR_WIDTH_EM)).coerceIn(1f, 24f)
        SelectionContainer {
            Text(
                ascii,
                fontFamily = FontFamily.Monospace,
                fontSize = fontSize.sp,
                lineHeight = (fontSize * 2f * MONO_CHAR_WIDTH_EM).sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

private fun randomCode(): String = "%06d".format(Random.nextInt(0, 1_000_000))

/**
 * The IPv4 address of the Wi-Fi network this device is currently on, or null
 * when it is not on one.
 *
 * Deliberately asks `ConnectivityManager` which network is active and whether it
 * is Wi-Fi, rather than guessing from interface names (`wlan0`, `ap0`). That
 * guess fails on hotspots, VPNs and `eth0` tablets, and it used to fall back to
 * `0.0.0.0`, which then went into the QR code as an unreachable address. No
 * address at all is better than a wrong one: the UI tells the user instead.
 */
private fun localWifiIpv4(context: Context): String? = runCatching {
    val cm = context.getSystemService(ConnectivityManager::class.java)
        ?: return@runCatching null
    val active = cm.activeNetwork ?: return@runCatching null
    val capabilities = cm.getNetworkCapabilities(active) ?: return@runCatching null
    if (!capabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
        return@runCatching null
    }
    val linkProperties = cm.getLinkProperties(active) ?: return@runCatching null
    linkProperties.linkAddresses
        .map { it.address }
        .filterIsInstance<Inet4Address>()
        .firstOrNull { !it.isLoopbackAddress() }
        ?.hostAddress
}.getOrNull()

/** Width of one monospace glyph, in em. Used only to size the QR block. */
private const val MONO_CHAR_WIDTH_EM = 0.6f
