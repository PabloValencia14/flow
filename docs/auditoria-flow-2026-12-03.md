# Auditoría de Flow · 3 de diciembre de 2026

**78/100, apta para uso controlado en Windows.** La revisión cubrió el cliente Windows, Android, las bibliotecas Rust, FlowHub y el instalador de la rama `migration/rust`. La puntuación refleja las pruebas pendientes en dispositivos y con distintos destinos de pegado.

| Área | Hallazgo | Ajuste incorporado |
|---|---|---|
| Arranque de Windows | Abrir Flow varias veces podía registrar varios capturadores para el mismo perfil. | Una instancia por perfil y sesión de Windows. Otro inicio interactivo muestra el panel existente. |
| Entrega del dictado | El pegado podía forzar el regreso a la aplicación anterior. La burbuja podía marcar como pegado un texto guardado únicamente en el historial. | Se comprueban el destino y el portapapeles antes de insertar. El panel permite regresar a su destino mientras siga siendo la ventana activa. El resultado distingue pegado, guardado y captura sin texto. |
| Captura y transcripción | La vista previa dependía de marcas por segmento. La unión tolerante podía descartar texto distinto en las zonas solapadas. | Groq permite usar las marcas por palabra para esa vista cuando coinciden con el texto filtrado. La unión en Rust exige coincidencia de frase. Whisper local comprueba la cancelación al iniciar el codificador y acota sus marcas al audio real. |
| Corrección de texto | Una edición podía recuperar una cantidad que el hablante había rectificado o cambiar un identificador. | Rust resuelve rectificaciones explícitas y valida cifras, horas, negaciones e identificadores. El texto preparado se usa cuando se descarta la edición. |
| Historial y sincronización | Windows esperaba a FlowHub después de guardar y pegar. Android contabilizaba tiempo de procesamiento como grabación y recurría al texto crudo si fallaba el corrector. | Windows entrega el resultado y sincroniza en segundo plano. Android mide la captura con reloj monotónico y usa el texto preparado como alternativa. |
| FlowHub Rust | Una configuración sin token podía escuchar en una dirección externa. | El proceso exige token fuera de loopback y valida esa condición antes de abrir la base. También hace falta configurar el token al publicar un listener local mediante un proxy inverso. |
| Instalador de Windows | En una actualización se forzaba el cierre de todos los procesos llamados Flow.Windows.exe. | El instalador comprueba el contenido del paquete y pide el cierre ordenado de la instancia que se va a actualizar. Si sigue abierta, detiene la actualización. |

## Evidencia

- **Rust.** Pasaron 36 pruebas del workspace con la función de Whisper local, incluidas las de fidelidad, segmentos, persistencia, autenticación e idempotencia.
- **Windows.** Pasó `Flow.Windows.Checks` con la DLL Rust obligatoria. El paquete abrió una copia aislada de la base real y un segundo lanzamiento recuperó el panel de la primera instancia. La instalación actualizada arrancó y cargó la DLL Rust.
- **Dictado local.** Una muestra sintética en español pasó por Whisper small y quedó guardada, con una única operación de sincronización, cuando el destino de pegado estaba ausente. Una captura vacía conservó el mismo número de registros.
- **FlowHub.** La prueba de compatibilidad pasó en ambos sentidos entre .NET y Rust con una base temporal, incluyendo autorización, reintentos y audio. Un proceso independiente rechazó una escucha externa sin token.
- **Android.** Se generó la APK de depuración y el lint registró cero errores y 29 avisos. El entorno local compiló la capa Kotlin y el paquete de depuración sin JNI. La validación de JNI en emulador corresponde al workflow de GitHub.

## Límites de la validación

- La prueba de pegado en un editor aislado quedó pendiente porque su ventana carecía de foco. Falta repetir con el atajo físico y con editores, navegadores y terminales.
- Android requiere verificar grabación, Accesibilidad e inserción en un dispositivo con la variante JNI. FlowHub de producción requiere una puesta en servicio separada.
- La validación de correcciones protege hechos reconocibles en el texto y puede descartar reformateos complejos. Los dictados largos todavía conservan audio en memoria. Esta auditoría no midió una diferencia de latencia entre versiones para dictados reales.
