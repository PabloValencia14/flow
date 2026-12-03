# Migración de Flow a Rust

El objetivo es trasladar a Rust la mayor parte posible de Flow por componentes
y comprobar la paridad antes de hacer cada sustitución. La primera prioridad
es el cliente de Windows. La interfaz WPF sirve de cliente durante la
transición. El contrato de sincronización de FlowHub y el formato de la base
de datos de Windows son los de la aplicación existente.

## Análisis acústico

`Flow.Core` analiza archivos WAV PCM de 16 bits, completos o por intervalo,
para detectar si hay energía compatible con el habla. El cliente llama al
núcleo Rust desde la finalización del dictado, la vista previa y los filtros
de segmentos de Groq y Whisper. La DLL recibe el búfer prestado durante la
llamada y devuelve si el WAV es válido y si contiene voz. La interfaz C
`flow_analyze_wave_speech_v1` devuelve `-1` para un WAV inválido, `0` para un
WAV sin voz y `1` cuando detecta voz. Los tiempos se expresan en ticks de
.NET y el par `0, 0` selecciona el búfer completo.

MSBuild compila la DLL x64 con Cargo y la incluye junto al ejecutable y en
la publicación autocontenida. Cargo se necesita al compilar. El usuario del
paquete publicado ejecuta el mismo cliente Windows con la DLL incluida.
El cargador usa el directorio del ensamblado para localizar la DLL.
[Destino Rust para Windows MSVC](https://doc.rust-lang.org/rustc/platform-support/windows-msvc.html) ·
[Búsqueda de DLL desde .NET](https://learn.microsoft.com/dotnet/api/system.runtime.interopservices.dllimportsearchpath?view=net-9.0)

## Reglas de dictado, reuniones y sonidos

`Flow.Core` ejecuta la limpieza de segmentos ASR, las reglas de dictado y
plantillas, la aceptación de correcciones, la selección de perfil y los
prompts de Groq y Ollama. También une fragmentos solapados de la vista previa
y del dictado local y genera las exportaciones de reuniones.

El cliente intercambia peticiones y respuestas JSON UTF-8 dentro del mismo
proceso con `flow_text_v1`. Rust libera sus respuestas mediante
`flow_free_text_v1`. Windows sigue proporcionando el nombre del proceso,
el título de ventana y la fecha con su formato regional. Los avisos de inicio,
parada y pegado se sintetizan en Rust como WAV PCM16. Su reproducción y la
selección de archivos personalizados siguen pasando por el adaptador Windows.

Para comprobar el núcleo y la llamada desde Windows, ejecuta desde la raíz:

```powershell
Push-Location Flow.Core
cargo test --locked --target x86_64-pc-windows-msvc
Pop-Location
dotnet run --project tests/Flow.Windows.Checks -c Release
```

## Siguientes componentes

1. **Datos locales.** Portar `LocalOutbox.cs` manteniendo tablas, identificadores,
   transacciones, cola de sincronización y límites del día local. Validar una
   copia de una base existente y usar una sola implementación de escritura.
2. **Proveedores y ciclo del dictado.** Trasladar Groq, Whisper, Ollama y la
   sincronización de `FlowClient.cs` respetando `protocol.md`. Comprobar
   previsualización, recuperación ante un fallo final, guardado previo al
   pegado y el funcionamiento sin conexión con los motores locales.
3. **Adaptador de Windows.** Migrar captura WASAPI, selección de micrófono,
   atajos, foco, portapapeles y credenciales. Probar micrófonos de
   comunicaciones, cambios de dispositivo, pulsar para hablar y doble toque
   en aplicaciones reales. Conservar la compatibilidad con las credenciales
   existentes en Windows.
4. **Ventana, burbuja y distribución.** Sustituir WPF cuando el núcleo y el
   adaptador tengan paridad. Verificar que la burbuja conserva el foco del
   editor, que la bandeja y el inicio automático funcionan y que el
   instalador actualiza desde una versión anterior.
5. **FlowHub.** Migrar el servidor verificando que los clientes actuales
   pueden seguir registrándose, sincronizando y transfiriendo audio con los
   mismos contratos y datos.
6. **Android.** Reutilizar las reglas portables y después migrar el motor de
   dictado y sincronización. Revisar la interfaz y los servicios de Android
   por separado, con pruebas de permisos, grabación e inserción real.
