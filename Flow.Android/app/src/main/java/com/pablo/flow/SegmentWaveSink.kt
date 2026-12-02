package com.pablo.flow

import java.io.BufferedOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.RandomAccessFile
import kotlin.math.abs

/** Writes only complete PCM frames. Legacy APKs without the DLL use the
 * same streaming strategy instead of retaining a full segment in memory. */
internal class SegmentWaveSink(private val output: File) {
    private var handle = RustCore.openWave(output.absolutePath)
    private val partial = File(output.absolutePath + ".partial")
    private var fallback: BufferedOutputStream? = null
    var bytesWritten: Long = 0
        private set
    private var closed = false

    init {
        if (handle == null) {
            check(!output.exists() && partial.createNewFile()) { "El segmento ya existe." }
            fallback = BufferedOutputStream(FileOutputStream(partial), 64 * 1024).also {
                it.write(WavPcm.encode(ByteArray(0), AudioRecorder.SAMPLE_RATE, 1))
            }
        }
    }

    fun append(buffer: ByteArray, count: Int): Float {
        check(!closed && count > 0 && count <= buffer.size && count % 2 == 0)
        check(bytesWritten + count <= 0xffffffffL - 36) { "Límite del formato WAV." }
        val peak = handle?.let { RustCore.appendWave(it, buffer, count) } ?: run {
            fallback!!.write(buffer, 0, count)
            var peak = 0
            var i = 0
            while (i < count) {
                val value = ((buffer[i].toInt() and 0xff) or (buffer[i + 1].toInt() shl 8)).toShort().toInt()
                peak = maxOf(peak, abs(value))
                i += 2
            }
            peak / 32768f
        }
        bytesWritten += count
        return peak
    }

    fun finish() {
        check(!closed)
        closed = true
        val native = handle
        handle = null
        if (native != null) {
            check(RustCore.closeWave(native, true) == bytesWritten) { "Tamaño del WAV incorrecto." }
        } else {
            fallback!!.close()
            fallback = null
            RandomAccessFile(partial, "rw").use { file ->
                fun writeIntLE(value: Long) {
                    repeat(4) { byte -> file.write(((value ushr (8 * byte)) and 0xff).toInt()) }
                }
                file.seek(4); writeIntLE(36 + bytesWritten)
                file.seek(40); writeIntLE(bytesWritten)
                file.fd.sync()
            }
            check(!output.exists() && partial.renameTo(output)) { "No se pudo publicar el segmento WAV." }
        }
    }

    fun abort() {
        if (closed) return
        closed = true
        handle?.let { RustCore.closeWave(it, false) }
        handle = null
        fallback?.close()
        fallback = null
    }
}
