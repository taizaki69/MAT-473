"""Extrae muestras de la exportación y localiza planos que conviene revisar."""

import json
import subprocess
import sys
import tempfile
from pathlib import Path


def review(path):
    metadata = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_entries",
        "format=duration,size:stream=codec_type,codec_name,width,height,avg_frame_rate",
        "-of", "json", str(path),
    ]))
    print(metadata)
    duration = float(metadata["format"]["duration"])
    if duration <= 0:
        raise ValueError("Duración inválida")
    sheet = Path(tempfile.mkdtemp(prefix="revision-")) / "planos.jpg"
    # Muestrear el centro de cada intervalo, también en clips cortos.
    step = duration / 12
    filters = (
        f"fps=1/{step}:round=near,scale=400:300:force_original_aspect_ratio=decrease,"
        "pad=400:300:(ow-iw)/2:(oh-ih)/2,tile=3x4"
    )
    subprocess.run([
        "ffmpeg", "-v", "error", "-i", str(path), "-an", "-vf", filters,
        "-frames:v", "1", "-q:v", "2", str(sheet),
    ], check=True)
    if not sheet.is_file():
        raise ValueError("No se pudo generar la hoja de planos")
    print("Planos por filas (s)", [round((i + 0.5) * step, 2) for i in range(12)], sheet)
    # A dos muestras por segundo, detectar cambios pequeños entre planos consecutivos.
    command = [
        "ffmpeg", "-v", "error", "-i", str(path), "-an", "-vf",
        "fps=2,scale=160:90,format=gray", "-f", "rawvideo", "-",
    ]
    with subprocess.Popen(command, stdout=subprocess.PIPE) as process:
        previous = process.stdout.read(160 * 90)
        start = 0
        index = 0
        while frame := process.stdout.read(160 * 90):
            index += 1
            changed = sum(abs(a - b) >= 12 for a, b in zip(previous, frame))
            if changed >= len(frame) * 0.03:
                report(start, index - 1)
                start = index
            previous = frame
        report(start, index)
        if process.wait():
            raise ValueError("Falló la decodificación del video")


def report(start, end):
    if end - start >= 6:
        print(f"Revisar movimiento entre {start / 2:.1f} y {end / 2:.1f} s")


if __name__ == "__main__":
    review(Path(sys.argv[1]).resolve(strict=True))
