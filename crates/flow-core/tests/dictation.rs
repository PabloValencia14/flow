use flow_core::dictation::*;
#[test]
fn filters_asr_hallucinations() {
    for raw in ["Transcribe literalmente las palabras pronunciadas.", "Gracias por ver el video.", "Gracias por ver este vídeo.", "Subtítulos realizados por la comunidad de Amara.org", "[Música]"] {
        assert_eq!(remove_asr_artifacts(raw), "", "{raw}");
    }
    assert_eq!(remove_asr_artifacts("Hola equipo. Gracias por ver el video."), "Hola equipo.");
    assert_eq!(clean_asr_segment_text("Gracias.", AsrConfidence { no_speech_probability: Some(0.35), ..Default::default() }), "");
    assert_eq!(clean_asr_segment_text("Gracias.", AsrConfidence { no_speech_probability: Some(0.03), avg_log_prob: Some(-0.15), ..Default::default() }), "Gracias.");
    assert!(needs_audio_energy_confirmation("Gracias.", Default::default()));
    assert!(!needs_audio_energy_confirmation("Para el metraje de las elecciones", AsrConfidence { no_speech_probability: Some(0.05), avg_log_prob: Some(-0.20), ..Default::default() }));
}
#[test]
fn text_cleanup_and_response_validation() {
    let options = CorrectionOptions::default();
    assert_eq!(prepare_for_correction("Hola eh… equipo equipo", &options), "Hola equipo");
    assert_eq!(clean_final("Texto final: Hola , equipo", &options), "Hola, equipo");
    assert!(try_accept_model_correction("Hola equipo", "Aquí tienes la corrección: Hola equipo", &options).is_none());
    assert!(try_accept_model_correction("Hola equipo", "{\"text\": \"Hola equipo\"}", &options).is_none());
    assert_eq!(try_accept_model_correction("hola equipo", "Hola equipo.", &options).as_deref(), Some("Hola equipo."));
}
#[test]
fn snippets_preserve_literals_and_boundaries() {
    assert_eq!(expand_snippets("firma, firmamento", &[("firma", "Pablo $1")]), "Pablo $1, firmamento");
}
