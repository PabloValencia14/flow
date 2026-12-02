package com.pablo.flow

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class NativeBridgeTest {
    @Test fun textAndEngineRequireRust() {
        val result = RustCore.invoke(JSONObject().put("operation", "prepare").put("text", "Hola eh… equipo equipo"))
        assertNotNull("JNI must be loaded", result)
        assertEquals("Hola equipo", result!!.getString("value"))
        val engine = RustCore.engine(JSONObject().put("operation", "groq_transcribe"))
        assertNotNull(engine)
        assertEquals("missing_credential", engine!!.getString("error"))
    }

    @Test fun actualSqliteAndWavRoundTrip() {
        val root = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, UUID.randomUUID().toString()).apply { mkdirs() }
        try {
            val database = File(root, "test.db")
            fun request(operation: String) = JSONObject().put("operation", operation)
                .put("database", database.absolutePath).put("layout", "android")
            val write = RustCore.store(request("store_write").put("entity", "dictations").put("entityId", "d1")
                .put("mutation", "create").put("payload", JSONObject().put("text", "hola mundo").put("durationMs", 1000)))
            assertNotNull(write)
            val history = RustCore.store(request("store_history"))!!.getJSONArray("value")
            assertEquals("hola mundo", history.getJSONObject(0).getString("text"))
            assertEquals(1, RustCore.store(request("store_pending"))!!.getJSONArray("value").length())

            val file = File(root, "segment.wav")
            val handle = RustCore.openWave(file.absolutePath)
            assertNotNull("Rust WAV sink must be loaded", handle)
            val pcm = byteArrayOf(0, -128, -1, 127, 1, 0)
            assertEquals(1f, RustCore.appendWave(handle!!, pcm, 4), 0.00001f)
            assertEquals(1f / 32768, RustCore.appendWave(handle, byteArrayOf(1, 0), 2), 0.00001f)
            assertFalse(file.exists())
            assertEquals(6L, RustCore.closeWave(handle, true))
            assertArrayEquals(WavPcm.encode(pcm, 16000, 1), file.readBytes())
        } finally { root.deleteRecursively() }
    }
}
