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
    private external fun nativeEngineCall(request: String, audio: ByteArray): String?
    private external fun nativeWaveOpen(path: String): Long
    private external fun nativeWaveAppend(handle: Long, buffer: ByteArray, count: Int): Float
    private external fun nativeWaveClose(handle: Long, publish: Int): Long

    fun openWave(path: String): Long? {
        if (!available) return null
        val handle = try { nativeWaveOpen(path) } catch (_: UnsatisfiedLinkError) { return null }
        check(handle > 0) { "No se pudo crear el WAV de la reunión." }
        return handle
    }

    fun appendWave(handle: Long, buffer: ByteArray, count: Int): Float =
        nativeWaveAppend(handle, buffer, count).also { check(it >= 0f) { "No se pudo escribir el audio." } }

    fun closeWave(handle: Long, publish: Boolean): Long =
        nativeWaveClose(handle, if (publish) 1 else 0).also { check(it >= 0) { "No se pudo cerrar el WAV." } }

    fun engine(request: JSONObject, audio: ByteArray = ByteArray(0)): JSONObject? {
        if (!available) return null
        return try {
            val raw = nativeEngineCall(request.toString(), audio)
                ?: return JSONObject().put("ok", false).put("error", "native_error")
            JSONObject(raw)
        } catch (_: UnsatisfiedLinkError) {
            null
        } catch (_: Exception) {
            JSONObject().put("ok", false).put("error", "invalid_response")
        }
    }

    fun correctionRequest(operation: String, text: String, apiKey: String, context: DictationCorrectionContext): JSONObject {
        val dictionary = JSONArray()
        context.personalDictionary.forEach { (word, replacement) ->
            dictionary.put(JSONArray().put(word).put(replacement ?: JSONObject.NULL))
        }
        return JSONObject().put("operation", operation).put("text", text).put("apiKey", apiKey)
            .put("targetApp", context.targetAppName ?: JSONObject.NULL)
            .put("dictionary", dictionary).put("options", options(context.options))
            .put("styleInstruction", context.styleInstruction ?: JSONObject.NULL)
    }

    fun store(request: JSONObject): JSONObject? {
        if (!available) return null
        val raw = try { nativeCall(request.toString()) } catch (_: UnsatisfiedLinkError) { return null }
        checkNotNull(raw) { "Flow Rust no devolvió respuesta." }
        val response = JSONObject(raw)
        check(response.optBoolean("ok")) { "La operación SQLite de Flow Rust no se pudo completar." }
        return response
    }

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
