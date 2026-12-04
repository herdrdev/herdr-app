// Where the bond-app orchestrator listens and where its D13 token file is. `npm run
// app:install` rewrites this file in the installed copy; the token itself is never
// written here: the mods read it from its 0600 file when they need it.
export const CONFIG = {
  api: "http://127.0.0.1:6969/api/v1",
  // null: ~/.bond-app/token (the orchestrator's default data dir)
  tokenFile: null,
  // Gasto/costes fuera por defecto (decisión 2026-11-19): el orquestador sigue
  // registrando cost_usd, pero la UI no lo muestra hasta que una configuración
  // en Ajustes lo active. Entonces esto será el valor de esa configuración.
  costs: false,
  // How to start the orchestrator (Ajustes «Arrancar orquestador»): app:install writes the
  // node and bin/bond-app.js it was installed from, with the port and data dir. null:
  // `bond-app start`.
  start: null,
};
