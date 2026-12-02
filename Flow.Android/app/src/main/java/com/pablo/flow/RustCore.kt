package com.pablo.flow

import org.json.JSONObject
import org.json.JSONArray

internal object RustCore {
    private val available by lazy {
        try {
            System.loadLibrary("flow_native")
            true
        } catch (_: UnsatisfiedLinkError) {
            false
        } catch (_: SecurityException) {
            false
        }
    }

    private external fun nativeCall(request: String): String?

    fun options(options: DictationCorrectionOptions) = JSONObject().apply {
        put("removeFillers", options.removeFillers)
        put("removeRepetitions", options.removeRepetitions)
        put("resolveSelfCorrections", options.resolveSelfCorrections)
        put("formatText", options.formatText)
    }

    fun invoke(request: JSONObject): JSONObject? {
        if (!available) return null
        return try {
            val raw = nativeCall(request.toString()) ?: return null
            JSONObject(raw).takeIf { it.optBoolean("ok") && it.has("value") }
        } catch (_: Exception) {
            null
        } catch (_: UnsatisfiedLinkError) {
            null
        }
    }

    fun text(operation: String, text: String, options: DictationCorrectionOptions): String? =
        invoke(JSONObject().put("operation", operation).put("text", text).put("options", options(options)))
            ?.optString("value")

    fun snippets(text: String, snippets: List<SnippetRecord>): String? {
        val entries = JSONArray()
        snippets.filter { it.trigger.isNotBlank() && it.expansion.isNotBlank() }
            .sortedByDescending { it.trigger.length }.take(100)
            .forEach { entries.put(JSONArray().put(it.trigger).put(it.expansion)) }
        return invoke(JSONObject().put("operation", "snippets").put("text", text).put("snippets", entries))
            ?.optString("value")
    }
}
