package dev.mwri.mwridrop.i18n

import android.app.LocaleManager
import android.content.Context
import android.content.SharedPreferences
import android.content.res.Configuration
import android.os.Build
import android.os.LocaleList
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.annotation.StringRes
import java.util.Locale

/**
 * The app's language: English or Persian, switchable while it runs.
 *
 * ## Why this is hand-rolled instead of `AppCompatDelegate.setApplicationLocales`
 *
 * The AppCompat backport of per-app languages needs `androidx.appcompat` *and*
 * an AppCompat theme. This module has neither: `build.gradle.kts` lists no
 * AppCompat dependency, `res/values/themes.xml` parents the framework
 * `android:Theme.Material.NoActionBar`, and [dev.mwri.mwridrop.MainActivity] is
 * a plain `ComponentActivity`. Adding AppCompat would mean changing the build
 * file and the theme, which is outside the scope of the localisation work, and
 * pulling in a whole support library to answer "which language?" is not
 * proportionate. So:
 *
 * - **Android 13+ (API 33, `targetSdk` 35)** uses the platform's own per-app
 *   language API, [LocaleManager.setApplicationLocales], declared to the system
 *   through the manifest's `android:localeConfig`. This is the correct API at
 *   this `targetSdk`: the platform persists the choice, applies it to *every*
 *   resource lookup in the process (notifications and the notification channel
 *   included), and lists both languages under Settings → Apps → mwri-drop →
 *   Language, so the in-app switch and the system screen cannot disagree. The
 *   framework recreates the activity to apply it, which is the documented
 *   behaviour; [dev.mwri.mwridrop.MainActivity] keeps its state in
 *   `rememberSaveable`, so nothing the user typed is lost by that.
 * - **Android 8–12 (API 26–32)** has no such platform API. The choice is kept
 *   in [SharedPreferences] and applied inside the process: the Compose tree is
 *   given a locale-overridden [Context] through a composition local (see
 *   `LanguageOverride` in MainActivity) that every string lookup goes through,
 *   and a matching layout direction so the interface mirrors; the notification
 *   code resolves its strings through [localized] with the same override. No
 *   restart, and none of the banned tricks: no `Resources.updateConfiguration`,
 *   no `Activity.recreate()`.
 *
 * [tag] reads the platform setting first and falls back to the preference, so
 * there is exactly one answer to "which language is this app in" on every API
 * level.
 */
object AppLanguage {

    const val ENGLISH = "en"
    const val PERSIAN = "fa"

    private const val TAG = "AppLanguage"
    private const val PREFS = "mwri-drop.language"
    private const val PREF_TAG = "tag"

    /** The language in force: [ENGLISH] or [PERSIAN]. */
    fun tag(context: Context): String {
        // Android 13+ stores the choice itself; it is authoritative when set,
        // because the system settings screen writes it as well as [remember].
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            platformTag(context)?.let { return it }
        }
        preferences(context).getString(PREF_TAG, null)?.let { return normalise(it) }
        // Nobody has chosen yet: follow the device, which is what a Persian
        // user's first launch should do.
        return normalise(Locale.getDefault().language)
    }

    fun isRtl(tag: String): Boolean = tag == PERSIAN

    /** The other language, for the switch that offers it. */
    fun other(tag: String): String = if (isRtl(tag)) ENGLISH else PERSIAN

    /**
     * Persist [tag] and, where the platform can do it, hand it to the system.
     *
     * Both stores are written on purpose: the preference is what API 26–32 read,
     * and the platform call is what makes notifications, the notification
     * channel and the system's per-app language screen agree on 33+.
     */
    fun remember(context: Context, tag: String) {
        val chosen = normalise(tag)
        preferences(context).edit().putString(PREF_TAG, chosen).apply()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setPlatformTag(context, chosen)
        }
    }

    /**
     * [base] with its resources pinned to [tag].
     *
     * A `createConfigurationContext` copy keeps every other field of the
     * configuration (density, font scale, screen size) and only swaps the
     * locale, so nothing but the language changes. Layout direction is set
     * explicitly: a mirrored layout is the other half of an RTL language, and
     * this is the configuration field Compose's `LocalLayoutDirection` is
     * derived from.
     */
    fun localized(base: Context, tag: String): Context {
        val configuration = Configuration(base.resources.configuration)
        val locale = Locale.forLanguageTag(normalise(tag))
        configuration.setLocale(locale)
        configuration.setLayoutDirection(locale)
        return base.createConfigurationContext(configuration)
    }

    /** [context] with its resources pinned to the language in force. */
    fun localized(context: Context): Context = localized(context, tag(context))

    /**
     * A string from the language in force.
     *
     * Used where there is no Compose tree to override — a foreground service
     * building a notification has to look the language up for itself.
     */
    fun string(context: Context, @StringRes id: Int, vararg args: Any): String =
        localized(context).getString(id, *args)

    // --------------------------------------------------------------- internals

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun platformTag(context: Context): String? {
        val manager = runCatching {
            context.applicationContext.getSystemService(LocaleManager::class.java)
        }.getOrNull() ?: return null
        val locales = runCatching { manager.applicationLocales }.getOrNull() ?: return null
        if (locales.isEmpty) return null
        return normalise(locales.get(0).language)
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun setPlatformTag(context: Context, tag: String) {
        val manager = runCatching {
            context.applicationContext.getSystemService(LocaleManager::class.java)
        }.getOrNull() ?: return
        runCatching { manager.applicationLocales = LocaleList.forLanguageTags(tag) }
            .onFailure { Log.w(TAG, "the platform refused the app locale: ${it.message}") }
    }

    private fun preferences(context: Context): SharedPreferences =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /**
     * This app ships two languages. Anything else — a device set to German, or
     * a stale preference — falls back to English, which is the `values/`
     * default, so "what the user sees" and "what the resources resolve" agree.
     */
    private fun normalise(language: String?): String =
        if (language == PERSIAN) PERSIAN else ENGLISH
}
