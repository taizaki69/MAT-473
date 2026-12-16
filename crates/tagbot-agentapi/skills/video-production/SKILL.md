---
name: video-production
description: Produce, edit and review video or animation for Discord. Use for rendered clips, motion graphics, narrated explainers and revisions. Skip for simple downloads or format conversions.
---

# Producción de video

## Dirección

- Respeta el formato pedido. Si el encargo deja libertad, elige un lenguaje visual deliberado según el público, el tema y el material disponible. Reserva las diapositivas narradas para quien pida una presentación.
- Antes del render, bosqueja una secuencia breve de planos con tiempos, acción, sonido y transiciones. Decide qué debe entenderse al ver cada plano sin leer el título. Prepara y mira un fotograma representativo antes de producir toda la pieza.
- Busca material específico del tema cuando aporte contexto. Para una animación, construye escenas con objetos que interactúen, profundidad, escala y movimiento coherente. Escoge las herramientas que permitan representar la acción. Evita simularla desplazando o deformando una ilustración plana.
- En un explicativo, muestra causas y consecuencias. Por ejemplo, sigue el recorrido del agua, acerca la cámara al sensor y muestra cómo el cambio del caudal afecta al nivel del depósito. Una etiqueta que cambia de color deja esa relación sin explicar.
- Mantén continuidad entre planos y varía el encuadre con intención. Evita repetir una plantilla con título, icono, contador y barra de progreso. Deja espacio y tiempo para leer los textos en un teléfono.
- Si hay voz, comprueba nombres, siglas, acentos y pausas. Monta sobre la duración real del audio. Sincroniza cada acción con la frase correspondiente y mantén la música por debajo de la voz.

## Revisión de la entrega

Trabaja fuera de /workspace/outputs/. Conserva allí únicamente los archivos finales solicitados. Para MP4 usa H.264 y yuv420p con audio AAC cuando corresponda. Calcula el bitrate a partir de la duración, reserva espacio para el sonido y el contenedor y comprueba el tamaño real.

Ejecuta sobre la exportación final:

```sh
python3 /workspace/skills/video-production/scripts/review.py /ruta/al/video.mp4
```

Abre la hoja de fotogramas resultante con el visor disponible. Revisa el inicio, los cortes, los intervalos señalados y el cierre en movimiento. Escucha la mezcla si el visor admite audio. Si falta FFmpeg o el visor, usa las herramientas disponibles para extraer y examinar fotogramas y declara las comprobaciones que no pudiste hacer.

Busca escenas intercambiables, acción ausente, recortes, textos pequeños, silencios y desajustes. Una pausa deliberada puede funcionar. Si el plano se estanca, cambia lo que ocurre en él. Evita añadir movimiento ornamental para mejorar una métrica. Corrige los defectos, vuelve a renderizar y verifica el archivo que vas a entregar.
