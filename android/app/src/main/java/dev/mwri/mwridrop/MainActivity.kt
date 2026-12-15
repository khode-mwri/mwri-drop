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
import androidx.annotation.PluralsRes
import androidx.annotation.StringRes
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
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import dev.mwri.mwridrop.i18n.AppLanguage
import dev.mwri.mwridrop.transfer.TransferEngine
import dev.mwri.mwridrop.transfer.TransferService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.net.Inet4Address
import java.util.Locale
import kotlin.random.Random

/**
 * The whole interface, in English or Persian.
 *
 * Every user-visible word comes from `res/values/strings.xml` or
 * `res/values-fa/strings.xml` and is resolved through [tr] with the language in
 * force; nothing here formats a sentence by hand. Layout mirroring is not done
 * in this file at all — [LanguageOverride] sets the layout direction and Compose
 * mirrors rows, start/end padding and icons from it.
 *
 * See [AppLanguage] for how the language is chosen, persisted and applied.
 */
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

// ------------------------------------------------------------ localisation

/**
 * The status line under the buttons.
 *
 * An enum rather than a resolved sentence: the words are looked up when the
 * line is drawn, so switching language re-renders the status in the new
 * language instead of leaving a stale English sentence on a Persian screen.
 */
private enum class TransferStatus { NONE, STARTING, COMPLETE, FAILED, STOPPED }

/**
 * The language-aware context [tr] resolves against.
 *
 * A separate composition local rather than a replacement for [LocalContext] on
 * purpose: everything else in the tree keeps the activity's own context, so
 * starting the transfer service and registering the state receiver behave
 * exactly as they did before, and only text lookups go through the override.
 */
private val LocalLanguageContext = staticCompositionLocalOf<Context?> { null }

/**
 * A string in the language in force.
 *
 * Deliberately not `stringResource`: this resolves against [LocalLanguageContext],
 * which [LanguageOverride] points at a locale-overridden context, so the switch
 * works no matter how a given Compose version implements `stringResource`
 * internally. `@ReadOnlyComposable` keeps the composition-local read on the
 * caller's scope, so a language change recomposes the text that depends on it.
 */
@Composable
@ReadOnlyComposable
private fun tr(@StringRes id: Int, vararg args: Any): String =
    (LocalLanguageContext.current ?: LocalContext.current).getString(id, *args)

/** [tr] for a `<plurals>` entry. */
@Composable
@ReadOnlyComposable
private fun trPlural(@PluralsRes id: Int, count: Int, vararg args: Any): String =
    (LocalLanguageContext.current ?: LocalContext.current).resources
        .getQuantityString(id, count, *args)

@Composable
@ReadOnlyComposable
private fun TransferStatus.text(): String = when (this) {
    TransferStatus.NONE -> ""
    TransferStatus.STARTING -> tr(R.string.status_starting)
    TransferStatus.COMPLETE -> tr(R.string.status_complete)
    TransferStatus.FAILED -> tr(R.string.status_failed)
    TransferStatus.STOPPED -> tr(R.string.status_stopped)
}

/**
 * Run [content] with resources and layout direction pinned to [tag].
 *
 * This is the API 26–32 half of the language switch: those versions have no
 * per-app language API, so the tree is given a context whose configuration
 * carries the chosen locale, and an explicit layout direction so rows, tab
 * order, `start`/`end` padding and auto-mirrored icons all flip together.
 *
 * On 13+ it changes nothing: the framework has already applied the same locale,
 * and [AppLanguage.localized] rebuilds the same configuration from the same tag.
 */
@Composable
private fun LanguageOverride(tag: String, content: @Composable () -> Unit) {
    val base = LocalContext.current
    val localized = remember(base, tag) { AppLanguage.localized(base, tag) }
    CompositionLocalProvider(
        LocalLanguageContext provides localized,
        LocalLayoutDirection provides if (AppLanguage.isRtl(tag)) {
            LayoutDirection.Rtl
        } else {
            LayoutDirection.Ltr
        },
        content = content,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AppRoot(
    initialShares: List<Uri>,
    onPickFiles: () -> Unit,
    onShareConsumed: () -> Unit,
) {
    // The activity's own context, read before the language override below: it is
    // what the language preference is stored against and what services start from.
    val context = LocalContext.current

    // Not rememberSaveable: AppLanguage.tag() is the persisted truth. Android 13+
    // recreates the activity when the app locale changes, and this must come back
    // as the language just chosen — not as the one saved in the instance state.
    var languageTag by remember { mutableStateOf(AppLanguage.tag(context)) }

    // A share hand-off is only ever consumed by the Send pane, so opening the
    // app from the share sheet has to land there; otherwise the files sit
    // unmentioned on the Receive tab.
    var tab by rememberSaveable { mutableStateOf(if (initialShares.isEmpty()) 0 else 1) }
    var running by rememberSaveable { mutableStateOf(false) }
    var status by rememberSaveable { mutableStateOf(TransferStatus.NONE) }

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
                        status = TransferStatus.COMPLETE
                    }

                    TransferService.STATE_FAILED -> {
                        running = false
                        status = TransferStatus.FAILED
                    }

                    TransferService.STATE_CANCELLED -> {
                        running = false
                        status = TransferStatus.STOPPED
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

    LanguageOverride(languageTag) {
        Scaffold(
            topBar = {
                TopAppBar(
                    title = { Text(tr(R.string.app_name)) },
                    actions = {
                        // The switch offers the *other* language, written in that
                        // language, which is the same control the desktop app puts
                        // in its header: readable whichever one is active.
                        TextButton(
                            onClick = {
                                val next = AppLanguage.other(languageTag)
                                AppLanguage.remember(context, next)
                                languageTag = next
                            },
                        ) {
                            Text(
                                if (AppLanguage.other(languageTag) == AppLanguage.PERSIAN) {
                                    tr(R.string.language_persian)
                                } else {
                                    tr(R.string.language_english)
                                },
                            )
                        }
                    },
                )
            },
        ) { padding ->
            Column(Modifier.padding(padding).fillMaxSize()) {
                TabRow(selectedTabIndex = tab) {
                    Tab(
                        selected = tab == 0,
                        onClick = { tab = 0 },
                        text = { Text(tr(R.string.tab_receive)) },
                    )
                    Tab(
                        selected = tab == 1,
                        onClick = { tab = 1 },
                        text = { Text(tr(R.string.tab_send)) },
                    )
                }
                when (tab) {
                    0 -> ReceivePane(
                        running = running,
                        status = status,
                        onStart = {
                            running = true
                            status = TransferStatus.STARTING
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
                            status = TransferStatus.STARTING
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun ReceivePane(
    running: Boolean,
    status: TransferStatus,
    onStart: () -> Unit,
) {
    val context = LocalContext.current
    // rememberSaveable, not remember: the code has to survive a configuration
    // change — the sender has already been told it, and Android 13+ recreates the
    // activity when the language changes. A fresh code mid-handshake is exactly
    // the kind of thing a language switch must not do.
    var code by rememberSaveable { mutableStateOf(randomCode()) }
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
        Text(tr(R.string.receive_code_label), style = MaterialTheme.typography.labelMedium)
        SelectionContainer {
            Text(
                code.chunked(3).joinToString(" "),
                fontSize = 44.sp,
                fontFamily = FontFamily.Monospace,
                textAlign = TextAlign.Center,
                // Arabic-Indic digits and a mirrored layout must not reach the
                // pairing code: it is compared digit by digit with the sender.
                // `.copy` rather than a fresh TextStyle, so the ambient size and
                // colour are exactly what they were before the pin.
                style = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr),
                modifier = Modifier.fillMaxWidth(),
            )
        }
        Text(tr(R.string.receive_code_hint), style = MaterialTheme.typography.bodySmall)

        Text(tr(R.string.receive_saved_to), style = MaterialTheme.typography.labelMedium)
        // A path: Latin, left to right, in both languages.
        Text(
            tr(R.string.receive_destination),
            fontFamily = FontFamily.Monospace,
            style = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr),
        )

        Text(tr(R.string.receive_address_label), style = MaterialTheme.typography.labelMedium)
        val reachable = address
        if (reachable == null) {
            Text(tr(R.string.receive_no_wifi), style = MaterialTheme.typography.bodyMedium)
            Text(tr(R.string.receive_no_wifi_hint), style = MaterialTheme.typography.bodySmall)
        } else {
            Text(
                reachable,
                fontFamily = FontFamily.Monospace,
                style = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr),
            )
        }

        val ascii = qr
        if (ascii != null) {
            Card {
                QrBlock(ascii, Modifier.fillMaxWidth().padding(8.dp))
            }
            Text(tr(R.string.receive_qr_hint), style = MaterialTheme.typography.bodySmall)
        } else if (reachable != null) {
            Text(tr(R.string.receive_qr_unavailable), style = MaterialTheme.typography.bodySmall)
        }

        Spacer(Modifier.height(8.dp))

        if (running || status != TransferStatus.NONE) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (running) CircularProgressIndicator(Modifier.height(20.dp))
                Text(
                    text = if (running && status == TransferStatus.NONE) {
                        tr(R.string.receive_waiting)
                    } else {
                        status.text()
                    },
                    // Logical start padding, not two literal spaces: the gap has
                    // to move to the other side in Persian.
                    modifier = Modifier.padding(start = 8.dp),
                )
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
        ) { Text(if (running) tr(R.string.receive_running) else tr(R.string.receive_start)) }

        // The notification's action was the only way to stop a transfer; the
        // desktop app has a Stop button on the screen, so this one does too.
        if (running) {
            OutlinedButton(
                onClick = { TransferService.stop(context) },
                modifier = Modifier.fillMaxWidth(),
            ) { Text(tr(R.string.action_stop)) }
        }

        Text(tr(R.string.receive_rename_note), style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
private fun SendPane(
    initialShares: List<Uri>,
    running: Boolean,
    status: TransferStatus,
    onPickFiles: () -> Unit,
    onShareConsumed: () -> Unit,
    onStart: () -> Unit,
) {
    val context = LocalContext.current
    var code by rememberSaveable { mutableStateOf("") }
    var address by rememberSaveable { mutableStateOf("") }
    // URI strings rather than Uris: a List<String> goes into the saved-state
    // bundle as-is, and the picked files must survive the activity recreation
    // Android 13+ performs when the language changes.
    var picked by rememberSaveable { mutableStateOf(initialShares.map(Uri::toString)) }
    var discovering by remember { mutableStateOf(false) }
    var peers by remember { mutableStateOf<List<Peer>>(emptyList()) }
    var searched by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()

    // A share-sheet hand-off pre-fills the file list.
    LaunchedEffect(initialShares) {
        if (initialShares.isNotEmpty()) {
            picked = initialShares.map(Uri::toString)
            onShareConsumed()
        }
    }

    val codeComplete = code.length == CODE_LENGTH
    val codeIncomplete = code.isNotEmpty() && !codeComplete

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        OutlinedTextField(
            value = address,
            onValueChange = { address = it },
            label = { Text(tr(R.string.send_address_hint)) },
            placeholder = {
                Text(
                    tr(R.string.send_address_example),
                    style = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr),
                )
            },
            singleLine = true,
            // An address is "192.168.1.42:47820": digits and dots stay in
            // logical order even on a right-to-left screen.
            textStyle = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = code,
            // Persian and Arabic keyboard digits are folded back to ASCII here;
            // the code the core compares is ASCII.
            onValueChange = { code = normaliseCode(it) },
            label = { Text(tr(R.string.send_code_hint)) },
            singleLine = true,
            isError = codeIncomplete,
            supportingText = if (codeIncomplete) {
                { Text(tr(R.string.send_code_invalid)) }
            } else {
                null
            },
            textStyle = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            modifier = Modifier.fillMaxWidth(),
        )

        Button(onClick = onPickFiles, modifier = Modifier.fillMaxWidth()) {
            Text(
                if (picked.isEmpty()) {
                    tr(R.string.send_pick)
                } else {
                    trPlural(R.plurals.send_picked_count, picked.size, picked.size)
                },
            )
        }

        OutlinedButton(
            onClick = {
                if (!discovering) {
                    scope.launch {
                        discovering = true
                        searched = false
                        // mDNS browsing blocks; it runs off the main thread and
                        // is bounded by TransferEngine's timeout.
                        peers = withContext(Dispatchers.IO) {
                            TransferEngine.discover().mapNotNull { Peer.parse(it) }
                        }
                        searched = true
                        discovering = false
                    }
                }
            },
            enabled = !discovering,
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (discovering) tr(R.string.send_searching) else tr(R.string.send_discover)) }

        // One tap per receiver found, so the address never has to be typed.
        peers.forEach { peer ->
            OutlinedButton(
                onClick = { address = peer.address },
                modifier = Modifier.fillMaxWidth(),
            ) {
                // Name, address and platform come from mDNS at runtime; only the
                // separator between them is literal.
                Text(
                    "${peer.name} · ${peer.address} · ${peer.platform}",
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
        if (searched && peers.isEmpty()) {
            Text(tr(R.string.send_no_receiver), style = MaterialTheme.typography.bodySmall)
        }

        Button(
            onClick = {
                onStart()
                TransferService.startSend(
                    context,
                    address,
                    code,
                    picked,
                )
            },
            enabled = !running && picked.isNotEmpty() && address.isNotBlank() && codeComplete,
            modifier = Modifier.fillMaxWidth(),
        ) { Text(tr(R.string.send_start)) }

        if (running) {
            OutlinedButton(
                onClick = { TransferService.stop(context) },
                modifier = Modifier.fillMaxWidth(),
            ) { Text(tr(R.string.action_stop)) }
        }

        if (running || status != TransferStatus.NONE) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (running) CircularProgressIndicator(Modifier.height(20.dp))
                if (status != TransferStatus.NONE) {
                    Text(status.text(), modifier = Modifier.padding(start = 8.dp))
                }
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
                // Modules are bidi-neutral blocks: pin the direction or a
                // right-to-left layout can reorder the rows.
                style = LocalTextStyle.current.copy(textDirection = TextDirection.Ltr),
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

/**
 * One receiver found by mDNS.
 *
 * `DropClient.discover` formats each peer as `addr|name|platform`; anything that
 * does not have those three fields is dropped rather than shown half-parsed.
 */
private data class Peer(val address: String, val name: String, val platform: String) {
    companion object {
        fun parse(raw: String): Peer? {
            val parts = raw.split('|')
            if (parts.size < 3) return null
            val address = parts[0].trim()
            if (address.isEmpty()) return null
            val name = parts[1].trim().ifEmpty { address }
            return Peer(address, name, parts[2].trim())
        }
    }
}

/**
 * A fresh pairing code.
 *
 * `Locale.ROOT` on purpose: `"%06d".format(...)` formats with the default
 * locale, and on a Persian device that produces Eastern Arabic digits (۱۲۳۴۵۶).
 * The code goes into the QR payload and is compared byte for byte by the core,
 * so it has to be ASCII.
 */
private fun randomCode(): String =
    String.format(Locale.ROOT, "%06d", Random.nextInt(0, 1_000_000))

/**
 * At most [CODE_LENGTH] ASCII digits from whatever the keyboard typed.
 *
 * A Persian keyboard produces ۰–۹ (an Arabic one ٠–٩), and both reach this app
 * as ordinary characters: they are folded back to ASCII here, because the code
 * on the wire is ASCII. Anything that is not a digit is dropped, which also
 * makes a pasted "123 456" work.
 */
private fun normaliseCode(raw: String): String = buildString {
    for (character in raw) {
        val digit = when (character) {
            in '0'..'9' -> character
            in '\u06F0'..'\u06F9' -> '0' + (character - '\u06F0')
            in '\u0660'..'\u0669' -> '0' + (character - '\u0660')
            else -> continue
        }
        if (length < CODE_LENGTH) append(digit)
    }
}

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

/** The pairing code is six digits on the wire; see the core's `PairingCode`. */
private const val CODE_LENGTH = 6
