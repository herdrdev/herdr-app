#!/usr/bin/env bash
set -euo pipefail
sandbox() { bash scripts/sandbox "$@"; }
case ${1:?setup, play or crop} in
  crop) echo '320:230:0:0' ;;
  setup)
    sandbox do app.zoom_reset
    sandbox do app.zoom_in
    sandbox do app.zoom_in
    sandbox click 562 572
    sandbox click 1006 82
    for space in website docs plugins service-api; do
      sandbox do space.new "$(jq -nc --arg name "$space" '{name:$name,focus:false}')"
    done
    sandbox do space.select '{"index":1}'
    sleep 3
    ;;
  play)
    sleep 2
    # Apply the same setting as Look > Space marks without covering the sidebar.
    bun -e '
      const file = `${process.env.HERDR_APP_HOME}/settings.json`;
      const settings = await Bun.file(file).json();
      (settings.layouts ??= {}).main ??= {};
      settings.layouts.main.space_marks = "letter";
      await Bun.write(file, JSON.stringify(settings, null, 2) + "\n");
    '
    ;;
esac
