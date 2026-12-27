package dev.local.androidai

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import java.net.Inet4Address
import java.net.NetworkInterface

/**
 * Local IPv4 addresses the gateway is reachable on when it binds 0.0.0.0
 * ("All interfaces (LAN / hotspot)").
 *
 * Why this exists: with the phone sharing its connection (Wi-Fi hotspot) or
 * joined to a Wi-Fi network, a client on the same network can call
 * `http://<phone-ip>:<port>/v1` directly — no tailscale/cloudflare tunnel.
 *
 * On this Motorola (Android 16) the hotspot AP shares the `wlan0` interface
 * with the Wi-Fi client (tethering reports `wlan0 - TetheredState`), so the
 * hotspot address is whatever IPv4 `wlan0` holds. On phones that put the AP on
 * `ap0`/`swlan0`/`softap0`, those interfaces carry their own 192.168.43.x.
 * Cellular interfaces (`rmnet*`, `ccmni*`) are filtered out: a client on the
 * hotspot cannot use the carrier-internal address.
 */
object LocalNetwork {

    /** One named address; `iface` is the Android interface name. */
    data class Addr(val iface: String, val ip: String)

    /** Interface names that are carrier/cellular, never reachable locally. */
    private val CELLULAR = listOf("rmnet", "ccmni", "pdp", "ppp", "tun", "dummy", "sit", "gre", "ip6")

    private fun isCellular(name: String): Boolean =
        CELLULAR.any { name.lowercase().startsWith(it) }

    private fun isHotspotInterface(name: String): Boolean {
        val n = name.lowercase()
        return n.startsWith("ap") || n.startsWith("swlan") || n.startsWith("softap") ||
            n == "wlan1" || n.startsWith("ap_br")
    }

    /**
     * True when the phone is currently sharing its connection as a Wi-Fi
     * hotspot (tethering). Uses ConnectivityManager's tethering capability,
     * which needs no special permission for reading.
     */
    fun isHotspotActive(ctx: Context): Boolean = runCatching {
        val cm = ctx.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
            ?: return false
        val networks = cm.allNetworks
        for (n in networks) {
            val caps = cm.getNetworkCapabilities(n) ?: continue
            if (caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) &&
                caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) &&
                caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_LOCAL_NETWORK)
            ) {
                // The tethered downstream network (wlan0 in AP mode) advertises
                // LOCAL_NETWORK with no INTERNET and no NOT_METERED-style
                // upstream; a normal Wi-Fi client network advertises INTERNET.
                if (!caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) return true
            }
            // Android 14+: tethering exposes a network with the
            // TETHERED capability marker; check for an AP interface instead.
        }
        // Fallback: an AP-named interface with an IPv4 address.
        addresses().any { isHotspotInterface(it.iface) }
    }.getOrDefault(false)

    /**
     * Every locally reachable IPv4 (Wi-Fi + hotspot + non-cellular), in a
     * stable order: hotspot, Wi-Fi, then the rest.
     */
    fun addresses(): List<Addr> {
        val out = mutableListOf<Addr>()
        runCatching {
            val all = NetworkInterface.getNetworkInterfaces() ?: return@runCatching
            for (nif in all) {
                if (!nif.isUp || nif.isLoopback) continue
                val name = nif.name
                if (isCellular(name)) continue
                for (a in nif.inetAddresses) {
                    if (a !is Inet4Address) continue
                    if (a.isLoopbackAddress) continue
                    val ip = a.hostAddress ?: continue
                    if (ip.startsWith("169.254.")) continue // link-local, no DHCP
                    out.add(Addr(name, ip))
                }
            }
        }
        return out.distinctBy { it.ip }.sortedWith(
            compareBy<Addr> {
                when {
                    isHotspotInterface(it.iface) -> 0
                    it.iface.lowercase().startsWith("wlan") -> 1
                    else -> 2
                }
            }.thenBy { it.iface }
        )
    }

    /**
     * The hotspot/tethering address, if the hotspot is up. On this phone the
     * AP is `wlan0`, so the Wi-Fi address doubles as the hotspot address while
     * tethering is active.
     */
    fun hotspotAddress(ctx: Context): Addr? {
        val list = addresses()
        list.firstOrNull { isHotspotInterface(it.iface) }?.let { return it }
        if (isHotspotActive(ctx)) {
            // AP on the shared wlan0: report the wlan address as the hotspot.
            return list.firstOrNull { it.iface.lowercase().startsWith("wlan") }
        }
        return null
    }

    /** Wi-Fi address (same-network client). */
    fun wifiAddress(ctx: Context): Addr? {
        val list = addresses()
        val hs = hotspotAddress(ctx)
        return list.firstOrNull { it != hs && it.iface.lowercase().startsWith("wlan") }
            ?: list.firstOrNull { it != hs }
    }
}
