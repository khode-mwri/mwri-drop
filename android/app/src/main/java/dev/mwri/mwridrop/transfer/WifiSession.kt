package dev.mwri.mwridrop.transfer

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.util.Log

/**
 * Pins this process to the Wi-Fi network for the duration of a transfer.
 *
 * Two separate problems, two separate fixes:
 *
 * 1. **Routing.** With mobile data on, Android may route new sockets over the
 *    cellular network even though Wi-Fi is connected. `bindProcessToNetwork`
 *    forces every socket created during the transfer onto Wi-Fi, so the
 *    transfer stays on the LAN and costs no mobile data.
 *
 * 2. **Sleep.** A Wi-Fi radio in power-save mode can drop frames or add tens
 *    of milliseconds of latency. A HIGH_PERF WifiLock keeps it awake — but
 *    only for the duration of a transfer, and it is always released, on
 *    success, failure and cancellation alike.
 *
 * Everything here is reference-counted by the caller and released in a single
 * `release()` that is safe to call twice.
 */
class WifiSession(private val context: Context) {

    private var wifiLock: WifiManager.WifiLock? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var boundNetwork: Network? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var released = false

    fun acquire() {
        if (released) return

        val wifiManager =
            context.applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager

        // HIGH_PERF is deprecated in name only on modern Android: it is still
        // the right mode for a bulk transfer, and the alternative (FULL) lets
        // the radio sleep mid-transfer.
        @Suppress("DEPRECATION")
        runCatching {
            wifiManager
                ?.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "mwri-drop:transfer")
                ?.apply {
                    setReferenceCounted(false)
                    acquire()
                }
                ?.also { wifiLock = it }
        }.onFailure { Log.w(TAG, "could not acquire WifiLock: ${it.message}") }

        // mDNS needs the multicast lock to *receive* multicast replies.
        runCatching {
            wifiManager
                ?.createMulticastLock("mwri-drop:mdns")
                ?.apply {
                    setReferenceCounted(false)
                    acquire()
                }
                ?.also { multicastLock = it }
        }.onFailure { Log.w(TAG, "could not acquire MulticastLock: ${it.message}") }

        bindToWifi()
    }

    /**
     * Ask for a Wi-Fi network and bind the process to it.
     *
     * The callback is kept so the binding survives the network going away and
     * coming back, which is exactly what happens when a phone sleeps.
     */
    private fun bindToWifi() {
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return

        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .build()

        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                boundNetwork = network
                cm.bindProcessToNetwork(network)
                Log.i(TAG, "bound to Wi-Fi network $network")
            }

            override fun onLost(network: Network) {
                if (boundNetwork == network) {
                    cm.bindProcessToNetwork(null)
                    boundNetwork = null
                    Log.w(TAG, "lost Wi-Fi network $network")
                }
            }
        }
        networkCallback = callback

        runCatching { cm.requestNetwork(request, callback) }
            .onFailure { Log.w(TAG, "could not request Wi-Fi network: ${it.message}") }
    }

    /** Release everything. Idempotent, and safe to call from any lifecycle path. */
    fun release() {
        if (released) return
        released = true

        val cm = context.getSystemService(ConnectivityManager::class.java)
        runCatching { cm?.bindProcessToNetwork(null) }
        networkCallback?.let { cb -> runCatching { cm?.unregisterNetworkCallback(cb) } }
        networkCallback = null
        boundNetwork = null

        runCatching { multicastLock?.takeIf { it.isHeld }?.release() }
        multicastLock = null

        runCatching { wifiLock?.takeIf { it.isHeld }?.release() }
        wifiLock = null

        Log.i(TAG, "wifi session released")
    }

    companion object {
        private const val TAG = "WifiSession"
    }
}
