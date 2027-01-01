#!/usr/bin/env bash
set -euo pipefail
sandbox() { bash scripts/sandbox "$@"; }
case ${1:?setup, play or crop} in
  crop) echo '960:488:320:0' ;;
  setup)
    scene_home="$HERDR_APP_SANDBOX_USER_HOME"
    project="$scene_home/projects/website"
    bun -e '
      import { mkdir } from "node:fs/promises";

      const [home, project] = Bun.argv.slice(1);
      await mkdir(`${project}/src`, { recursive: true });
      await Bun.write(`${project}/src/routes.ts`, `import { renderPage } from "./page";

const routes = new Map([
  ["/", { title: "Home", view: "home" }],
  ["/docs", { title: "Documentation", view: "docs" }],
  ["/about", { title: "About", view: "about" }],
]);

export function handleRequest(request: Request) {
  const { pathname } = new URL(request.url);
  const route = routes.get(pathname);
  if (!route) return new Response("Not found", { status: 404 });

  return new Response(renderPage(route), {
    headers: { "content-type": "text/html; charset=utf-8" },
  });
}
`);

      const config = `${home}/.config/btop`;
      await mkdir(config, { recursive: true });
      await Bun.write(`${config}/btop.conf`, `color_theme = "dracula"
theme_background = True
shown_boxes = "cpu mem net"
show_disks = False
`);
    ' "$scene_home" "$project"
    git init -q -b main "$project"
    git -C "$project" add src/routes.ts
    git -C "$project" -c user.name=Herdr -c user.email=demo@example.com -c commit.gpgsign=false \
      commit -qm 'Add website routes'

    sandbox do app.zoom_reset
    sandbox do app.zoom_in
    sandbox do app.zoom_in
    sandbox click 562 572
    sandbox click 1006 82
    sandbox do space.new "$(jq -nc --arg folder "$project" --arg config "XDG_CONFIG_HOME=$scene_home/.config" '{
      name:"website", tab:"Activity", folder:$folder,
      argv:["env",$config,"btop","--utf-force","--update","500"]
    }')"
    sandbox do tab.new "$(jq -nc --arg folder "$project" '{
      name:"Editor", folder:$folder,
      argv:["vim","-Nu","NONE","-n","-R","--cmd","set termguicolors","+syntax on","+colorscheme habamax","+highlight Normal guibg=#223832 guifg=#e3ebe3","+set number","src/routes.ts"]
    }')"
    sleep 1
    sandbox do tab.select '{"index":1}'
    sleep 18
    ;;
  play)
    sandbox sequence '[["move",650,400,525,34,12],["sleep",1.8],["click",525,34]]'
    ;;
esac
