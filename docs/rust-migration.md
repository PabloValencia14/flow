# Migración de Flow a Rust — estado de trabajo

Base: 2d47299a74ef0be2a799d80f8ce1c26c1a7c054c. Rama migration/rust.

## Componentes escritos

- flow-core: limpieza de dictados, filtros ASR, snippets, protocolo v1, detección acústica, Groq Whisper, corrección Groq/Ollama, análisis y corrección de reuniones. Feature experimental local-whisper para modelos ggml existentes (tiny, base, small); necesita WAV PCM16 mono 16 kHz.
- flow-hub: servidor Axum, SQLite con esquema histórico, REST v1, WebSocket, autenticación, eventos idempotentes, exportaciones y audio. No sustituir el servicio .NET sin pruebas cruzadas.
- flow-store: compatibilidad con esquemas SQLite de ambos clientes, escrituras atómicas y outbox, estadísticas, aplicación de eventos remotos y cliente REST. Integrado mediante FFI/JNI en el guardado de dictados con outbox, aplicación de eventos pull con cursor, ACK y estadísticas/borrado en Windows. El resto de las rutas y el transporte HTTP de los clientes siguen parcialmente en el host; CI usa bases temporales.
- flow-native: DLL Windows y JNI Android. Los clientes existentes llaman al código Rust cuando se encuentra la biblioteca para procesamiento de texto, Groq y corrección Ollama (Windows). El fallback legado se mantiene para instalaciones sin biblioteca. El acceso a Credential Manager/Keystore permanece en el host. Las peticiones de Windows permiten cancelar mediante una bandera nativa. No hay nuevas claves almacenadas.

## Compilación experimental

Windows (PowerShell):

    cargo build -p flow-native --release
    dotnet run --project tests/Flow.Windows.Checks -c Release
    dotnet run --project Flow.Windows/Flow.Windows.csproj

Android (Linux con SDK 35, NDK y cargo-ndk):

    rustup target add aarch64-linux-android x86_64-linux-android
    cargo ndk -t arm64-v8a -t x86_64 -o Flow.Android/app/src/main/jniLibs build -p flow-native --release
    cd Flow.Android
    bash gradlew test assembleDebug lintDebug

Servidor (usar rutas de prueba y puerto distinto):

    cargo test --workspace --all-targets
    cargo build -p flow-hub --release

La configuración usa los mismos nombres FLOW_HUB_*; no arrancar el servidor contra una base de producción antes de verificar copias, exports y protocolo. Consultar crates/flow-hub/README.md.

## Límites / criterios antes de retirar implementación anterior

- Windows: todavía WPF/Win32 y .NET; la captura real, atajos, burbuja, portapapeles, credenciales, UI, instalación y Whisper local antiguo siguen en C#. Se necesita completar la integración del almacenamiento, transporte y sesión local Whisper, validar latencia/cancelación y portar o conservar conscientemente la capa de plataforma. No hay frontend Tauri implementado.
- Android: UI Compose, grabación, permisos, Keystore, servicios y sincronización actual siguen en Kotlin. JNI no sustituye servicios Android; hay que completar la integración flow-store/sync y comprobar el APK en un dispositivo real. La firma y los datos de las instalaciones no se han modificado.
- FlowHub: falta probar clientes existentes contra el servidor Rust mediante un entorno aislado, Windows Service, streaming de audio (límite temporal 256 MiB en memoria), consistencia de exportaciones, limpieza de archivos huérfanos y recuperación de fallos.
- El motor Whisper local Rust es opcional; no se ha probado con un modelo/audio real ni se ha conectado al cliente Windows. El proceso de descarga y la caché del modelo siguen pendientes.
- El instalador ZIP existente no se ha reemplazado. La rama y PR son borradores, no una release.
- El workflow de Android se fija a Ubuntu 24.04 tras los fallos de configuración de sdkmanager en Ubuntu 26.04. Las pruebas nativas del último cambio y la compilación Android requieren confirmación.
- Los checks de CI son evidencia de compilación/pruebas automatizadas, no de validación en los dispositivos del propietario. No retirar C#/Kotlin ni fusionar hasta cumplir acceptance.md.
