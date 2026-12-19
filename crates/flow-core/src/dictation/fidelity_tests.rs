use super::{clean_final, prepare_for_correction, try_accept_model_correction, CorrectionOptions};

#[test]
fn keeps_the_corrected_time_and_the_actual_negation() {
    let options = CorrectionOptions::default();
    let raw =
        "eh dile a marta que llego a las nueve no perdona a las diez y que no cambie la reserva";
    let prepared = prepare_for_correction(raw, &options);
    assert_eq!(
        prepared,
        "dile a marta que llego a las diez y que no cambie la reserva"
    );
    let good = "Dile a Marta que llego a las 10:00 y que no cambie la reserva.";
    assert_eq!(
        try_accept_model_correction(raw, good, &options).as_deref(),
        Some(good)
    );
    for bad in [
        "Dile a Marta que llego a las nueve y que no cambie la reserva.",
        "Dile a Marta que llego a las diez y que cambie la reserva.",
    ] {
        assert!(try_accept_model_correction(&prepared, bad, &options).is_none());
    }
}

#[test]
fn protects_the_corrected_quantity_identifier_and_budget() {
    let options = CorrectionOptions::default();
    let raw = "vale para el pedido necesitamos doce cajas no no diez cajas el código es AB-319 y el presupuesto máximo son 149,90 euros";
    let prepared = prepare_for_correction(raw, &options);
    assert_eq!(prepared, "vale para el pedido necesitamos diez cajas el código es AB-319 y el presupuesto máximo son 149,90 euros");
    assert_eq!(prepare_for_correction(&prepared, &options), prepared);
    let good = "Para el pedido necesitamos 10 cajas. El código es AB-319 y el presupuesto máximo es de 149.90 €.";
    assert_eq!(
        try_accept_model_correction(raw, good, &options).as_deref(),
        Some(good)
    );
    for bad in [
        good.replace("10 cajas", "12 cajas"),
        good.replace("AB-319", "AB-391"),
        good.replace("AB-319", "ab-319"),
        good.replace("149.90", "149.09"),
        good.replace('€', "$"),
    ] {
        assert!(
            try_accept_model_correction(raw, &bad, &options).is_none(),
            "{bad}"
        );
    }
}

#[test]
fn leaves_literal_negations_and_ambiguous_edits_intact() {
    let options = CorrectionOptions::default();
    for raw in [
        "no pidas doce cajas, pide diez",
        "a las nueve no a las diez",
        "A las nueve no, a las diez sí",
        "A las nueve, no, a las diez sí",
        "La reunión es a las nueve, no, a las diez no puedo.",
        "La reunión es a las nueve, no, a las diez y media no puedo.",
        "No no cambies nada",
        "Ha dicho «necesitamos doce cajas no no diez cajas»",
    ] {
        assert_eq!(prepare_for_correction(raw, &options), raw);
    }
    let raw = "A las siete, no, a las ocho. No uses nueve cajas.";
    assert_eq!(
        prepare_for_correction(raw, &options),
        "A las ocho. No uses nueve cajas."
    );
    let options = CorrectionOptions {
        resolve_self_corrections: false,
        ..options
    };
    assert_eq!(prepare_for_correction(raw, &options), raw);
    assert!(
        try_accept_model_correction(raw, "A las ocho. No uses nueve cajas.", &options).is_none()
    );
}

#[test]
fn accepts_structural_formatting_and_protects_literal_contact_details() {
    let options = CorrectionOptions::default();
    let raw =
        "escribe a eh@example.org consulta https://example.org/R2?x=15 y trae treinta y dos cajas";
    let good =
        "1. Escribe a eh@example.org.\n2. Consulta https://example.org/R2?x=15.\n3. Trae 32 cajas.";
    assert_eq!(
        try_accept_model_correction(raw, good, &options).as_deref(),
        Some(good)
    );
    for bad in [
        good.replace("x=15", "x=51"),
        good.replace("eh@example.org", "eh@example.com"),
        good.replace("32 cajas", "30 cajas"),
    ] {
        assert!(
            try_accept_model_correction(raw, &bad, &options).is_none(),
            "{bad}"
        );
    }
}

#[test]
fn distinguishes_clock_minutes_qualifiers_and_numeric_signs() {
    let options = CorrectionOptions::default();
    for (raw, good, bad) in [
        (
            "llega a las nueve y media",
            "Llega a las 09:30.",
            "Llega a las 09:15.",
        ),
        (
            "llega a las nueve de la noche",
            "Llega a las 9 de la noche.",
            "Llega a las 9 de la mañana.",
        ),
        (
            "mide −5,25 grados",
            "Mide -5.25 grados.",
            "Mide 5.25 grados.",
        ),
        ("usa 15 por ciento", "Usa 15 %.", "Usa 50 %."),
    ] {
        assert_eq!(
            try_accept_model_correction(raw, good, &options).as_deref(),
            Some(good)
        );
        assert!(
            try_accept_model_correction(raw, bad, &options).is_none(),
            "{bad}"
        );
    }
    assert_eq!(
        clean_final("Código AB-319 y 11 11", &options),
        "Código AB-319 y 11 11"
    );
}

#[test]
fn rejects_a_truncated_correction_even_without_protected_facts() {
    let source = "El equipo revisará las propuestas durante la mañana y enviará los documentos corregidos al departamento jurídico después de la reunión.";
    let options = CorrectionOptions::default();
    assert!(try_accept_model_correction(source, "El equipo revisará las propuestas durante la mañana.", &options).is_none());
    let complete = "El equipo revisará las propuestas durante la mañana. Y enviará los documentos corregidos al departamento jurídico después de la reunión.";
    assert_eq!(try_accept_model_correction(source, complete, &options).as_deref(), Some(complete));
}
