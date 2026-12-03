# Migración de Flow a Rust — estado actual

La rama principal es `main` y contiene la aplicación Rust. La rama `legacy` conserva la última versión C# independiente.

## Implementación

- flow-core: procesamiento de texto, ASR, snippets, protocolo v1, Groq Whisper/GPT-OSS, Ollama, análisis de reuniones y Whisper local con modelos ggml existentes. Whisper se conecta al cliente Windows mediante flow-native, caché de modelo y cancelación. La descarga de modelos sigue en el host .NET.
- flow-hub: Axum, SQLite, REST v1, WebSocket, token, reuniones y exportaciones; audio por streaming con SHA-256 incremental, archivo temporal y publicación tras validación. Límite configurable FLOW_HUB_MAX_AUDIO_BYTES (4 GiB por defecto). Servicio Windows nativo y script de instalación aislada.
- flow-store: esquemas originales, historial, diccionario, snippets, ajustes, estadísticas, cola y ACK, persistencia y outbox atómicos para dictados/reuniones, recepción con cursor transaccional. Transporte HTTP conectado en Windows/Android, con streaming de audio.
- flow-native: DLL Windows y JNI Android. El cliente Windows usa la feature local-whisper para el motor local. Se mantienen implementaciones anteriores como fallback de instalaciones sin DLL. Los accesos a Credential Manager/Keystore permanecen en el host.

## Compilación y pruebas

    cargo test --workspace --all-targets
    cargo build -p flow-hub --release
    cargo test -p flow-native --features local-whisper
    cargo build -p flow-native --release --features local-whisper

Windows: ejecutar installer/Build-FlowInstaller.ps1 para generar ZIP autocontenido .NET + DLL Rust. El workflow Native bridge checks publica ZIP de pruebas, DLL y APK debug. Requiere el toolchain Rust MSVC x64, .NET SDK 9, compilador C/C++/CMake y libclang para Whisper. El instalador comprueba que el paquete contiene la DLL Rust antes de sustituir la aplicación.
Android: cargo-ndk con SDK 35, NDK 27.2 y JDK 17; ver workflow Native bridge checks. El APK debug no sustituye un APK firmado con otra clave.

Servidor: FlowHub/install-flowhub-rust-service.ps1 instala una instancia aislada, por defecto C:\FlowHubRust, servicio FlowHubRust y puerto 8791. No modifica FlowHub original. Las variables FLOW_HUB_* y la base SQLite v1 mantienen compatibilidad; no reutilizar datos reales sin copia de seguridad y pruebas. El workflow FlowHub compatibility prueba .NET → Rust → .NET con SQLite temporal, idempotencia, autorización, audio y rangos, además de arranque/parada de servicio en Windows.

## Decisiones y límites

- Windows aún conserva la interfaz WPF, integración Win32, captura real NAudio, atajos, burbuja, portapapeles, credenciales, descarga de modelos y partes de la orquestación en C#. Android conserva Compose, permisos, grabación, servicios, accesibilidad, Keystore y partes de la orquestación en Kotlin. No existe todavía frontend Tauri ni reemplazo integral de C#/Kotlin.
- El transporte Rust exige HTTPS salvo loopback y direcciones IPv4 de Tailscale 100.64.0.0/10. Las URL pueden incluir el prefijo de un proxy inverso. Las credenciales van en el almacén del sistema, fuera de la URL.
- Las exportaciones de archivos de reunión no son atómicas con SQLite. Puede haber archivos huérfanos después de borrados/interrupciones; falta un mantenimiento seguro.
- Las pruebas de CI no sustituyen el uso real en MSI/tableta/móvil, la latencia de captura/transcripción con modelos descargados, la revisión visual o la compatibilidad con una copia real de datos del usuario.
- No se ha hecho merge, release ni despliegue. Mantener el PR en borrador hasta validar el último commit y todos los criterios de acceptance.md.


## Decisión sobre UI y audio

Se mantienen WPF y Compose, WASAPI/NAudio y Android AudioRecord: no se ha medido una ventaja suficiente de cambiar a WebView/Tauri, CPAL o AAudio para justificar los riesgos de regresión de accesibilidad, ventanas y micrófono. La integración física con el sistema permanece nativa.

Android: grabación de reuniones por bloques PCM16 hacia un escritor WAV Rust de 64 KiB, con cabecera actualizada al finalizar y publicación mediante rename. El fallback sin biblioteca también escribe por streaming. Los límites de segmento se cuentan por muestras, no por tiempo de reloj. Los .partial no se eliminan automáticamente tras un fallo; recuperar manualmente si es necesario. El archivo completo se sigue leyendo para cada petición individual a Groq, por lo que la reducción afecta a la fase de captura, no a toda la transcripción.

Windows: análisis de energía en Rust por FFI binaria, conversión y remuestreo WASAPI en bloques (se conserva WDL), reutilización de buffer intercalado y supresión de la copia de rango PCM y listas completas. La captura original todavía conserva el audio de una sesión en RAM. Se requiere una medición real de latencia, memoria y calidad de audio para comparar controladores o frameworks; no se atribuyen ganancias de rendimiento medidas a Rust sin datos.

## Comprobaciones de integración obligatorias

El workflow Native bridge checks verifica el núcleo real (FLOW_REQUIRE_RUST=1 en Windows) y ejecuta NativeBridgeTest en un emulador Android x86_64/API 35. Comprueba texto, motor sin credenciales, SQLite y WAV a través de JNI. Un build release Android sin las dos bibliotecas JNI falla. Usar Flow.Android/build-rust.ps1 para compilar localmente; no sustituir la APK firmada instalada con una debug sin comprobar la clave de firma. En Windows, si falta el audio de una reunión, el cliente la mantiene pendiente y sigue sincronizando los demás cambios.
