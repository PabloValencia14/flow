# Migración de Flow a Rust

Estado: primer módulo, no sustituye todavía a los clientes ni a FlowHub. Base: 2d47299a74ef0be2a799d80f8ce1c26c1a7c054c.

## Realizado

- Workspace Cargo y crate flow-core.
- Limpieza determinista, validación de respuesta, snippets y filtros ASR portados desde Windows, con pruebas derivadas de las comprobaciones existentes.
- Se adopta inicialmente la implementación de Windows como referencia, que incluye los filtros ASR más recientes. Android conserva por ahora sus diferencias (límite de 100 snippets, normalización, etc.). Se necesita comprobar la paridad Unicode y de expresiones regulares.

- Modelos JSON de FlowHub v1 portados desde los records de Program.cs; pruebas de camelCase y valores por defecto. No incluye transporte, validación de timestamps ni persistencia.

## Pendiente antes de sustituir la versión estable

1. Ejecutar cargo test --workspace, corregir divergencias, generar Cargo.lock y comprobar en CI Windows/Linux/Android.
2. Portar modelos, prompts, Groq, Ollama, Whisper local, captura y análisis acústico, exportación de reuniones.
3. Migrar persistencia local conservando esquema SQLite, outbox, migraciones y secretos nativos. No modificar datos reales sin copia y pruebas de actualización.
4. FlowHub: Axum/Tokio, SQLite, todos los endpoints REST y WebSocket del protocolo v1, idempotencia, secuencias, autenticación, audio con SHA-256 y rangos, exportaciones; pruebas de compatibilidad con los clientes antiguos.
5. Windows: UI equivalente, atajo, bandeja, captura, foco, portapapeles, Credential Manager e instalador. Evaluar Tauri 2 y APIs nativas.
6. Android: Rust para lógica compartida; JNI y capa nativa para servicios de accesibilidad, permisos, Keystore, grabación, tiles y UI. Preservar ID de aplicación y firma.
7. Validar criterios de acceptance.md y comparar con la versión estable antes de retirar código antiguo.

No se ha compilado ni desplegado este módulo desde el entorno de chat. No es una migración completa.
