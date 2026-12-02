package com.pablo.flow

import android.annotation.SuppressLint
import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import androidx.core.content.ContextCompat
import java.io.File
import kotlin.math.max

data class MeetingAudioSegment(val index: Int, val file: File, val startedAtMs: Long, val endedAtMs: Long)

/** Long-running recorder that limits loss and memory use by rotating WAV files. */
class MeetingSegmentRecorder(
    private val context: Context,
    private val directory: File,
    private val onLevel: (Float) -> Unit = {},
    private val segmentDurationMs: Long = 5 * 60 * 1_000L
) {
    @Volatile private var recording = false
    private var recorder: AudioRecord? = null
    private var worker: Thread? = null
    private val segments = mutableListOf<MeetingAudioSegment>()
    @Volatile private var captureFailure: Exception? = null

    @Synchronized
    @SuppressLint("MissingPermission")
    fun start() {
        check(!recording) { "La grabación de la reunión ya está activa." }
        check(ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            "Android aún no ha concedido permiso para el micrófono."
        }
        directory.mkdirs()
        val minimum = AudioRecord.getMinBufferSize(
            AudioRecorder.SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        )
        check(minimum > 0) { "Android no ofrece un buffer válido para la reunión." }
        val bufferSize = max(minimum, AudioRecorder.SAMPLE_RATE * 2 / 5)
        val created = AudioRecord(
            MediaRecorder.AudioSource.MIC,
            AudioRecorder.SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
            bufferSize
        )
        check(created.state == AudioRecord.STATE_INITIALIZED) {
            created.release()
            "No se pudo abrir el micrófono para la reunión."
        }
        segments.clear()
        captureFailure = null
        try {
            created.startRecording()
            check(created.recordingState == AudioRecord.RECORDSTATE_RECORDING) { "No se pudo iniciar el micrófono." }
        } catch (error: Exception) {
            created.release()
            throw error
        }
        recorder = created
        recording = true
        worker = Thread({ capture(created, bufferSize) }, "flow-meeting-capture").apply { start() }
    }

    fun stop(): List<MeetingAudioSegment> {
        val active: AudioRecord
        val activeWorker: Thread?
        synchronized(this) {
            if (!recording && recorder == null) return emptyList()
            recording = false
            active = recorder ?: return emptyList()
            activeWorker = worker
            runCatching { active.stop() }
        }
        activeWorker?.join(3_000)
        if (activeWorker?.isAlive == true) {
            runCatching { activeRecorder.release() }
            activeWorker.join(1_000)
        }
        check(activeWorker?.isAlive != true) { "El grabador todavía está cerrando el audio; se conservan los segmentos." }
        synchronized(this) {
            runCatching { active.release() }
            recorder = null
            worker = null
            onLevel(0f)
            captureFailure?.let { throw IllegalStateException("Error de captura; se conservan los segmentos grabados.", it) }
            return segments.toList()
        }
    }

    @Synchronized
    fun isRecording(): Boolean = recording

    private fun capture(active: AudioRecord, bufferSize: Int) {
        var index = 0
        val epoch = System.currentTimeMillis()
        var frames = 0L
        var firstFrame = 0L
        val framesPerSegment = (segmentDurationMs.coerceIn(1L, 300_000L) * AudioRecorder.SAMPLE_RATE / 1000).coerceAtLeast(1)
        var sink: SegmentWaveSink? = null
        val buffer = ByteArray(bufferSize.coerceAtMost(256 * 1024).let { it - it % 2 })
        fun fileFor(index: Int) = File(directory, "segment-%04d.wav".format(index))
        fun at(frame: Long) = epoch + frame * 1000 / AudioRecorder.SAMPLE_RATE
        fun publish() {
            val current = sink ?: return
            current.finish()
            synchronized(this) { segments += MeetingAudioSegment(index, fileFor(index), at(firstFrame), at(frames)) }
            sink = null
            index++
            firstFrame = frames
        }
        try {
            while (recording) {
                val count = active.read(buffer, 0, buffer.size, AudioRecord.READ_BLOCKING)
                if (count < 0) {
                    if (!recording) break
                    error("AudioRecord devolvió $count")
                }
                if (count == 0) continue
                check(count % 2 == 0) { "Audio PCM16 incompleto." }
                var offset = 0
                var peak = 0f
                while (offset < count) {
                    val current = sink ?: SegmentWaveSink(fileFor(index)).also { sink = it }
                    val remaining = ((framesPerSegment - (frames - firstFrame)) * 2).coerceAtMost((count - offset).toLong()).toInt()
                    val data = if (offset == 0) buffer else buffer.copyOfRange(offset, offset + remaining)
                    peak = maxOf(peak, current.append(data, remaining))
                    offset += remaining
                    frames += remaining / 2
                    if (frames - firstFrame >= framesPerSegment) publish()
                }
                onLevel(peak)
            }
            publish()
        } catch (error: Exception) {
            captureFailure = error
        } finally {
            runCatching { sink?.abort() }
            onLevel(0f)
        }
    }
}
