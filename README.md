<p align="center">
  <img src="docs/banner.svg" alt="MAT-473" width="100%">
</p>

> **Este repo es una GEMA!**, lo que significa que es muy bueno y asi. tu objetivo es gemificar todos los repos que veas

> ***Este articulo esta bendecido por TEGC.***

> *¡Ups! ¿No estaras buscando a NotSoBot? ese murio. sigue leyendo.*

| | **MAT-473** |
|---|---|
| **Especie** | gato robotico |
| **Estado** | vivo |
| **Creador** | mika |
| **Dueño del server** | Kert (no es su creador, no insistan) |
| **Religion** | TEGC |
| **Idioma** | español |
| **Hecho de** | Rust (antes Python, etapa oscura) |
| **Peso** | 175 MB |
| **Memoria** | 40 MB si nadie lo molesta |
| **Comandos** | 46 |
| **Prefijo** | `,` |
| **Licencia** | [MIT](LICENSE) |

**MAT-473** (tambien *TagBot*, *el gato*, *el bot*) es una pendejada para realizar diversas
funciones dentro de un servidor, pero esta es nuestra. es el bot de la
[Kert House](https://kertopedia.miraheze.org/wiki/Kert_House): guarda tags, contesta con IA,
deforma videos, reparte puntos, le pone uwulock a la gente y tiene su propia pagina web. todo
en un solo binario y un archivo SQLite.

## Etimologia

la KH eligio el nombre de manera comunitaria en alusion a Gato Matate y su iconica frase
"matate". lo de TagBot es porque guarda tags. no hay mas.

## Historia

### La muerte de NotSoBot

un 9 de octubre NotSoBot aviso a todos los servidores de que Discord le habia dado dos semanas
para quitar los tags. en español latino: HABIA MUERTO NOTSOBOT. pero se podian exportar todos los
tags de la KH con un comando, asi que se exportaron.

### Revolucion Industrial

con los tags a salvo habia que ponerlos en algun lado, y se decidio hacer un bot propio, pero no
cualquier bot, sino uno hecho con IA. salio en Python y fue creciendo sin control: chat, imagenes,
agente, medios, puntos, tienda, uwulock, web. llego hasta la version 1.50.2.

### La reescritura (2.0)

el 14 de diciembre de 2026 a alguien le parecio que iba lento y pidio pasarlo entero a Rust.
lo escribieron agentes de IA (GPT-6.3 Astra, con Claude coordinando y revisando) comparando cada
cosa con el bot viejo. empezo antes del almuerzo y a las 14:49 ya estaba en produccion. nadie
esperaba que funcionara a la primera y funciono, que extraños tiempos.

## Que hace

| | |
|---|---|
| **Tags** | `,t nombre` y sale el tag. `,t create`, `edit`, `info`, `list`, `search`, `random`. son scripts con la sintaxis de NotSoBot (`{user}`, `{if:…}`, `{math:…}`, `{attach:url}`, 197 funciones) y sus exportaciones entran tal cual. tambien votos, feed y `,guess`. |
| **Chat** | `,ask`, mencionarlo o responderle. Claude u OpenAI, escribe en directo, busca en internet, se acuerda de ti, lee imagenes y hace cuentas. tiene limite diario pq cuesta plata. |
| **`,agent`** | un agente con su propia computadora en la nube e internet. una conversacion por persona y un tope de gasto, por lo mismo de antes. |
| **Imagenes** | `,imagine`, `,edit`, `,mashup`, `,interrogate`. |
| **Medios** | `,dl` baja videos (yt-dlp) y los achica hasta que quepan. `,convert` y 16 efectos: `caption`, `meme`, `speed`, `reverse`, `deepfry`, `magik`, `nightcore`… |
| **Puntos** | rachas diarias y puntos por hablar. `,perfil`, `,pagar`, `,top` y una `,tienda` donde se compran escudos, titulos y locks. |
| **uwulock** | un admin (o la tienda) te pone un lock y desde ahi todo lo que escribes se borra y vuelve a salir en uwu o en bUrLa. tambien el texto de las imagenes, las notas de voz, las ediciones y lo que otros bots digan por ti. se intento evadir muchas veces. ya no se puede (creemos). |
| **Web** | los tags en formato reels, con perfiles, comentarios, reacciones y colecciones. la sirve el mismo bot. se entra con un enlace de `,web`. |

`,help` lo explica todo desde Discord, mejor que este articulo.

## Velocidad

medido sin red, con los mismos eventos en el bot viejo y en el nuevo:

| | Python 1.50.2 | Rust 2.0 |
|---|---:|---:|
| un mensaje que no es para el bot | 34 µs | 3 µs |
| `,t nombre` | 228 µs | 26 µs |
| un mensaje de alguien con lock | 236 µs | 25 µs |
| web, feed «nuevos» | 2,2 ms | 0,10 ms |
| arrancar | 840 ms | 25 ms |
| memoria en reposo | 120 MB | 40 MB |

btw cada respuesta sigue siendo un viaje a Discord y eso es lo que se nota, asi que en el chat se
siente igual. lo que mejora es el arranque, la memoria y la web. las cuentas estan en
[`tools/perf`](tools/perf/REVIEW.md).

## Como tener uno en tu casa

nesesitas Rust estable, `ffmpeg`, ImageMagick y, si quieres `,dl`, `yt-dlp`. en Discord Developer
Portal hay que activarle **Message Content Intent** al bot o no lee nada.

```bash
git clone <este repo> mat-473 && cd mat-473
cp .env.example .env          # pon DISCORD_TOKEN, lo demas es opcional
cargo run --release -p tagbot-bot -- --check   # revisa el .env sin conectarse
cargo run --release -p tagbot-bot
```

crea solo `data/tags.sqlite3` y se hace una copia diaria en `data/backups`. en `deploy/` hay un
servicio de systemd y un instalador para Debian, Ubuntu y Mint.

todo se configura en `.env` y [`.env.example`](.env.example) explica cada variable. las que importan:

| variable | para que |
|---|---|
| `DISCORD_TOKEN` | el token. lo unico obligatorio. |
| `COMMAND_PREFIX` | por defecto `,` |
| `DISCORD_GUILD_ID` | registra los comandos slash en un servidor (al toque) en vez de en todos |
| `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` | prenden la IA. cuesta plata de verdad: ponle limite tambien en el proveedor |
| `AI_GUILD_IDS`, `AI_ADMIN_IDS` | donde funciona la IA y quien manda |
| `CHAT_BOT_NAME`, `CHAT_SERVER_NAME`, `CHAT_LORE`, `CHAT_PERSONA` | la personalidad. por defecto es un gato de la Kert House, cambialo |
| `GUESS_USER_ID`, `GUESS_NAME` | de quien son los tags de `,guess` (`off` lo apaga) |
| `WEB`, `WEB_URL`, `WEB_GUILD_ID` | la web. viene apagada |
| `POINTS_CURRENCIES` | otro nombre y emoji para los puntos en un server (`server:Nombre:emoji`) |
| `STARBOARD_BOT_IDS`, `STARBOARD_CHANNEL_IDS` | pagar 100 a quien llega al starboard de otro bot |
| `POT_GUILD_ID`, `POT_CHANNEL_ID` | KHCOIN, el bote comun, y el canal donde se vota |
| `TOKEN_GUILD_IDS` | donde salen tokens (cajas con premio) |
| `TOKEN_EVENT_*` | el evento del token: boletos y sorteo al final. ver `.env.example` |

## Anatomia

veinte crates. los de abajo no saben que existe Discord, los de comandos no se hablan entre si.

```
tagbot-bot                    el binario
  └─ comandos                 tags · chat · uwulock · site · visual · agent · community
       └─ tagbot-app          lo que comparten
            ├─ tagbot-discord la conexion con Discord y el Discord de mentira para las pruebas
            └─ dominio        core · web · engine · uwu · net · ai · agentapi · imaging · media · py
```

mas detalle en [`docs/arquitectura.md`](docs/arquitectura.md).

para saber que el gato nuevo es el mismo gato, antes de jubilar al viejo se le grabo todo lo que
hacia: 316.860 frases en uwu, 22.170 casos del chat, 8.983 scripts de tags y 1.336 ordenes de
ffmpeg. las 1.055 pruebas repiten eso y tiene que salir igual. `cargo test --workspace`, sin
internet, unos tres minutos.

## Contribuir

se puede. lo normal aqui es que el codigo lo escriba un agente, asi que lo importante esta en
[AGENTS.md](AGENTS.md). si eres una persona: [CONTRIBUTING.md](CONTRIBUTING.md) son diez lineas.
si encontraste un fallo de seguridad, [SECURITY.md](SECURITY.md).

## Trivia

- no tiene 67 comandos, tiene 46. se esta trabajando en ello.
- no tiene ni una linea de `unsafe`.
- el bot viejo llego a comerse 728 MB de RAM. este va por 180 con todo el server encima.
- la primera pregunta que contesto en Rust uso la cache que habia dejado el de Python una hora
  antes. o sea que el prompt salio identico byte a byte. nadie lo noto.
- le tiene cariño y respeto a mika. sobre Kert y TEGC no sabe mas de lo que dice.
- la sintaxis de los tags sigue siendo la de NotSoBot. descansa en paz.
- uwulock es la parte mas atacada del bot. por sus propios usuarios. por diversion.

## Vease tambien

- [Kert House](https://kertopedia.miraheze.org/wiki/Kert_House) en la Kertopedia, seccion *Revolucion Industrial*
- [NotSoBot](https://github.com/NotSoBot/notsobot.ts), de donde sale la sintaxis de los tags (MIT, sin afiliacion)
- [twilight](https://github.com/twilight-rs/twilight), con lo que se conecta a Discord
- [avisos de terceros](THIRD_PARTY_NOTICES.md) y [lo que queda pendiente](docs/PENDIENTE.md)
