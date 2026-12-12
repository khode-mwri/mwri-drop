package dev.mwri.mwridrop

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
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
import java.net.NetworkInterface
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
        absorbShareIntent(intent)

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
        absorbShareIntent(intent)
    }

    private fun absorbShareIntent(intent: Intent?) {
        if (intent == null) return
        val uris: List<Uri> = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(
                @Suppress("DEPRECATION") intent.getParcelableExtra(Intent.EXTRA_STREAM),
            )
            Intent.ACTION_SEND_MULTIPLE -> @Suppress("DEPRECATION") (
                intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM) ?: arrayListOf()
                )
            else -> return
        }
        if (uris.isNotEmpty()) {
            pendingShares = uris
            // The share sheet intent is single-use; clear it so a rotation does
            // not re-open the same files.
            intent.action = null
        }
    }

    private fun maybeAskForNotificationPermission() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        val granted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
        if (!granted) askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AppRoot(
    initialShares: List<Uri>,
    onPickFiles: () -> Unit,
    onShareConsumed: () -> Unit,
) {
    var tab by remember { mutableStateOf(0) }

    Scaffold(
        topBar = { TopAppBar(title = { Text("mwri-drop") }) },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            TabRow(selectedTabIndex = tab) {
                Tab(selected = tab == 0, onClick = { tab = 0 }, text = { Text("Receive") })
                Tab(selected = tab == 1, onClick = { tab = 1 }, text = { Text("Send") })
            }
            when (tab) {
                0 -> ReceivePane()
                else -> SendPane(initialShares, onPickFiles, onShareConsumed)
            }
        }
    }
}

@Composable
private fun ReceivePane() {
    val context = LocalContext.current
    var code by remember { mutableStateOf(randomCode()) }
    var running by remember { mutableStateOf(false) }
    var address by remember { mutableStateOf("") }
    var qr by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(Unit) {
        address = withContext(Dispatchers.IO) { localWifiAddress() } + ":${TransferService.DEFAULT_PORT}"
        qr = TransferEngine.qrPayload(address, code)?.let { TransferEngine.qrAscii(it) }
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
        Text(address, fontFamily = FontFamily.Monospace)

        qr?.let {
            Card {
                SelectionContainer {
                    Text(
                        it,
                        fontFamily = FontFamily.Monospace,
                        fontSize = 4.sp,
                        lineHeight = 4.sp,
                        modifier = Modifier.padding(8.dp),
                    )
                }
            }
            Text(
                "Scan this from the desktop app, or type the code above.",
                style = MaterialTheme.typography.bodySmall,
            )
        }

        Spacer(Modifier.height(8.dp))

        if (running) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.height(20.dp))
                Spacer(Modifier.height(4.dp))
                Text("  Waiting for a sender…")
            }
        }

        Button(
            onClick = {
                running = true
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
    onPickFiles: () -> Unit,
    onShareConsumed: () -> Unit,
) {
    val context = LocalContext.current
    var code by remember { mutableStateOf("") }
    var address by remember { mutableStateOf("") }
    var picked by remember { mutableStateOf(initialShares) }
    var busy by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf("") }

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
                busy = true
                status = "Starting…"
                TransferService.startSend(
                    context,
                    address,
                    code,
                    picked.map(Uri::toString),
                )
            },
            enabled = !busy && picked.isNotEmpty() && address.isNotBlank() && code.length == 6,
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Send") }

        if (busy) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.height(20.dp))
                Text("  $status")
            }
        }
    }
}

private fun randomCode(): String = "%06d".format(Random.nextInt(0, 1_000_000))

/**
 * The device's IPv4 address on the Wi-Fi interface.
 *
 * Deliberately returns the Wi-Fi address rather than "the first non-loopback
 * one": a phone with a VPN or a cellular interface would otherwise advertise
 * an address the peer cannot reach.
 */
private fun localWifiAddress(): String {
    return runCatching {
        NetworkInterface.getNetworkInterfaces().toList()
            .filter { it.isUp && !it.isLoopback }
            .filter { name -> name.name.startsWith("wlan") || name.name.startsWith("ap") }
            .flatMap { it.inetAddresses.toList() }
            .filterIsInstance<Inet4Address>()
            .firstOrNull()
            ?.hostAddress
    }.getOrNull() ?: "0.0.0.0"
}
