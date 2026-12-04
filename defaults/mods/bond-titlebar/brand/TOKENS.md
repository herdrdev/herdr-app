# bond en herdr-app: tokens y diferencias

La app toma el nuevo diseño creado con opendesign (`/home/jose/gitrepos/bondv2/design/kanban.html`,
paleta `--bond-500`..`--bond-950`, JetBrains Mono en toda la interfaz) y el logo oficial de bond,
adaptados a lo que permite herdr-app: temas con colores con nombre, mods con `theme()`,
imágenes SVG con `image()`. Sin HTML ni CSS.

## Dónde se cambia cada cosa

| Qué | Fichero |
| --- | --- |
| Colores (claro y oscuro) | `app/themes/bond-light.json` y `app/themes/bond-dark.json`: esta tabla, en JSON |
| Qué color usa cada parte (columna, franja, contador) | `brand.js` de cada mod (copias idénticas): `stateColor`, con fallback a los nombres de herdr |
| Tamaños, radios, textos | `UI` en `brand.js` |
| Logo | `app/brand/*.svg` (isotipo y wordmark, claro y oscuro; `bond-app.svg` es el icono del lanzador) |
| Fuentes y tema del layout | raíz de `app/layouts/bond.json` (`theme`, `font`, `ui_font`) |

Tras cambiar algo: `npm run app:install` (hot reload en la ventana). Si cambias un color de
esta tabla, cambia también la fila de aquí: `npm run test:ui` comprueba que coinciden y que el
texto sigue en AA (4,5:1).

## Mapeo de tokens

Cada fila: el nombre en herdr-app, su valor en claro y en oscuro (lo que hay en los temas), y
de qué token del diseño web sale. `bond_*` son nombres propios del tema (herdr-app los pasa a
`theme()` tal cual); con otro tema, los mods usan el nombre de herdr que se indica.

| herdr-app | claro | oscuro | web (claro / oscuro) | notas |
| --- | --- | --- | --- | --- |
| `background` | `#ffffff` | `#07090e` | blanco / `--bond-950` (`#07090e`) | terminal, fondo general |
| `foreground` | `#0f172a` | `#f8fafc` | slate-900 / slate-50 (`#f8fafc`) | texto principal |
| `canvas` | `#f8fafc` | `#07090e` | `--bond-950` (`#f8fafc`) / `--bond-950` (`#07090e`) | canvas general del tablero |
| `chrome` | `#ffffff` | `#0d1118` | `--bond-900` (`#ffffff`) / `--bond-900` (`#0d1118`) | barras, columnas, paneles |
| `surface` | `#ffffff` | `#121721` | blanco / `--bond-850` (`#121721`) | tarjetas y subbloques |
| `popover` | `#ffffff` | `#121721` | blanco / `--bond-850` (`#121721`) | diálogos y popups |
| `raised` | `#f1f5f9` | `#171e2c` | `--bond-850` (`#f1f5f9`) / `--bond-800` (`#171e2c`) | chips, contadores, inputs |
| `hover` | `#cbd5e140` | `#1e2638` | `--bond-750` (`#cbd5e1`) / `--bond-750` (`#1e2638`) | velo / hover al pasar ratón |
| `selected` | `#0284c71f` | `#0284c726` | `--accent` suave | tarjeta/sesión activa |
| `border` | `#e2e8f0` | `#222d42` | `--bond-border` (`#e2e8f0` / `#222d42`) | borde principal |
| `input` | `#cbd5e1` | `#2e3d59` | `--bond-border-light` (`#cbd5e1` / `#2e3d59`) | borde de inputs y botones |
| `ring` | `#0284c7` | `#38bdf8` | `--accent` (`#0284c7`) / `--accent-hover` (`#38bdf8`) | foco y selección |
| `muted` | `#475569` | `#94a3b8` | `--bond-500` (`#475569`) / slate-400 (`#94a3b8`) | texto secundario |
| `dim` | `#556477` | `#8da0ba` | `--bond-600` (`#64748b`) ajustado a AA | texto terciario (diferencia 2) |
| `accent` | `#0369a1` | `#38bdf8` | `--accent-hover` (`#0369a1`) / `--accent-hover` (`#38bdf8`) | acento de marca (diferencia 1) |
| `accent_foreground` | `#ffffff` | `#07090e` | blanco / oscuro | texto sobre el acento |
| `solid` | `#0369a1` | `#0369a1` | `--accent-hover` (`#0369a1`) | botón primario (AA contra blanco) |
| `solid_foreground` | `#ffffff` | `#ffffff` | texto blanco del botón | |
| `working` | `#047857` | `#34d399` | emerald-700 / emerald-400 | agente trabajando / gasto |
| `blocked` | `#b91c1c` | `#f87171` | rose-700 / rose-400 | errores y peligro |
| `done` | `#0369a1` | `#38bdf8` | sky-700 / sky-400 | finalizado |
| `idle` | `#556477` | `#8da0ba` | = `dim` | |
| `unknown` | `#556477` | `#8da0ba` | = `dim` | |
| `bond_teal` | `#0d9488` | `#10b981` | teal / `--success` (`#10b981`) | |
| `bond_cyan` | `#0284c7` | `#0284c7` | `--accent` (`#0284c7`) | |
| `bond_indigo` | `#4f46e5` | `#8b5cf6` | indigo / `--purple` (`#8b5cf6`) | |
| `bond_ready` | `#64748b` | `#94a3b8` | slate-500 / slate-400 | columna Ready |
| `bond_running` | `#047857` | `#34d399` | emerald-700 / emerald-400 | columna Running |
| `bond_waiting` | `#a16207` | `#facc15` | yellow-700 / yellow-400 | columna Waiting |
| `bond_finished` | `#0369a1` | `#38bdf8` | sky-700 / sky-400 | columna Finished |
| `bond_error` | `#dc2626` | `#ef4444` | rose-600 / rose-500 | columna Error |
| `bond_verifying` | `#4f46e5` | `#818cf8` | indigo-600 / indigo-400 | estado verifying |
| `bond_pr_ready` | `#0369a1` | `#38bdf8` | sky-700 / sky-400 | estado pr_ready |
| `bond_blocked` | `#a16207` | `#facc15` | yellow-700 / yellow-400 | estado blocked |
| `bond_failed` | `#dc2626` | `#ef4444` | rose-600 / rose-500 | estado failed |

Los colores de estado solo se usan como relleno (puntos, franjas, bordes de columna): se exige
3:1 contra el fondo (WCAG 1.4.11), no 4,5:1. Los ANSI de la terminal siguen la misma paleta.

## Logo

- Isotipo: dos chevrones redibujados sobre el PNG (proporciones medidas), con un degradado
  horizontal por chevrón con los colores muestreados del logo: en claro, de marino `#01216a` a
  cyan `#02d0f9`; en oscuro, de índigo `#3443fb` a cyan `#00f2fd`.
- Wordmark: «bond» en letras geométricas redondeadas (un solo path); marino `#012368` en claro y
  `#f8fafc` en oscuro.
- La barra de título elige la versión por la luminancia del tema que se muestre (`isDark`), así
  que también acierta con otros temas.

## Diferencias que se han tenido que salvar

1. **Acento claro `#0369a1`, no `#0284c7`.** La marca clara del diseño (`#0284c7`) da
   4,1:1 como texto sobre blanco; en la app el acento colorea texto y enlaces, así
   que se usa `#0369a1` (5,9:1). `#0284c7` se queda para `ring` y `bond_cyan`, que no son texto.
2. **Gris terciario ajustado para AA.** `#64748b` da 3,9:1 sobre `#07090e` / `#171e2c`;
   en la app es texto terciario de las tarjetas, así que `dim` es `#8da0ba` en oscuro (5,6:1)
   y `#556477` en claro (5,3:1).
3. **Botón primario con contraste AA.** En el diseño web el botón es `bg-sky-600` (`#0284c7`) con texto blanco,
   que da 3,9:1. En herdr-app `solid` usa `#0369a1` con texto `#ffffff` (5,9:1) para garantizar WCAG AA.
4. **Tipografía monospaced completa.** El diseño de opendesign usa JetBrains Mono en toda la interfaz.
   Se configura `"ui_font": "JetBrains Mono"` y `"font": "JetBrains Mono"` en `bond.json` y en todos los mods.
5. **Sin HTML/CSS directo en herdr-app.** El diseño web de `kanban.html` usa clases Tailwind y flexboxes HTML.
   En herdr-app se traslada a árboles de elementos GPUI (`div()`, `h_flex()`, `v_flex()`), preservando las 5 columnas,
   el plegado en modo sesión, las métricas globales, el modal de nuevo ticket y la shell del contenedor (D23).
6. **Dos ficheros de tema.** Un tema de herdr-app es un solo modo; por eso hay `bond-light` y `bond-dark`, y
   el layout los une con `"theme": {"light": "bond-light", "dark": "bond-dark"}`.

## Lo que no se puede cambiar desde el layout

- **Icono de la ventana, de la barra de tareas y del lanzador de herdr-app.** Salen de
  `herdr-app.desktop` (`Icon=herdr-app`, `StartupWMClass=herdr-app`), que es de herdr-app.
  `npm run app:install -- --launcher` añade un lanzador propio «bond» con el icono de bond
  (`bond-app.desktop`), sin tocar el de herdr-app.
- **Pantallas propias de herdr-app** (bienvenida, ajustes, novedades, paleta): llevan su logo y
  no son mods del layout.
- **El selector de temas** puede poner otro tema encima del de bond; es decisión de la persona.
