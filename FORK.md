# Megamind App — fork fino do Herdr

Este repositório é um fork de [herdrdev/herdr-app](https://github.com/herdrdev/herdr-app) (Apache-2.0).
O objetivo é seguir o upstream de perto e customizar o mínimo.

## Regras

1. **Mod primeiro.** Tudo que der para fazer como layout ou mod vai em `megamind/` (pacote instalado em
   `~/.config/herdr-app`), não no código do app.
2. **`defaults/` em segundo.** Telas do próprio app (welcome, settings, palette) só mudam em `defaults/frame/`
   quando um mod não alcança.
3. **Rust por último.** `src/`, `crates/` e `vendor/` ficam iguais ao upstream. Exceções: marca (nome, ícone,
   bundle id) e endereço do feed de atualização. Toda exceção é listada abaixo.
4. **Sincronizar toda semana.** O workflow `upstream-sync` abre um PR com o merge de `upstream/master`.
   Conflito fora das exceções abaixo significa que a regra 3 foi quebrada.

## Versões do Megamind Desktop

A versão do pacote `herdr-app` em `Cargo.toml` é a versão do Desktop, independente da versão do Herdr, do `mm` e do Agent. A partir de `0.2.0`, use SemVer: `0.2.1` para correções, `0.3.0` para novas funcionalidades. Não renumere releases publicadas nem mova tags antigas. Busque o upstream com `git fetch --no-tags upstream master`.

- `just release-tag` mostra a tag esperada (`v0.2.0`), sem criar ou publicar nada. Use o título **Megamind Desktop v0.2.0** e a versão sem `v` no changelog e no feed.
- Antes de publicar, confira o `Cargo.lock`, rode os checks de release e valide a tag e a primeira entrada do changelog com `scripts/release-tag v0.2.0`. O workflow de publicação só aceita tags estáveis. Para testar uma build sem publicar, use `workflow_dispatch` em uma branch.

## Limite da substituição no macOS

O updater nativo troca o próprio bundle. Os dois instaladores só substituem
`~/Applications/Megamind.app`; pedem que a pessoa saia normalmente se estiver
em uso. O teste é do executável de destino, não de apps com nome parecido.
Não há migração do Electron neste repositório. `scripts/mac-dmg` cria uma
imagem para arrastar no Finder, sem gancho de instalação. Quem renomeia o
Electron para `Megamind-desktop-antigo.app` precisa **antes da renomeação**
confirmar o bundle e a instância original, solicitar saída normal e cancelar
se a saída não for confirmada no prazo. O desktop novo não conhece a identidade
dessa instância e não tenta localizá-la ou encerrá-la na inicialização.

## Exceções ao upstream

| Arquivo | Por quê |
|---|---|
| `Cargo.toml`, `Cargo.lock`, `justfile`, `scripts/release-tag`, `scripts/test_distribution.py`, `README.md`, `CHANGELOG.md` | versão e tags próprias do Desktop, instruções de instalação e histórico do fork |
| `FORK.md`, `PRODUCT.md`, `.github/workflows/upstream-sync.yml` | este fork (`PRODUCT.md`: o que é o Megamind, para quem; lido pelo skill de design impeccable) |
| `defaults/themes/mm-*.json`, `defaults/themes/megamind-*.json`, `src/settings.rs`, `src/settings/shipped/mm-dune-0.2.1.json` | oito temas MM; Dune recebe a revisão somente sobre o arquivo original, sem substituir edições pessoais |
| `defaults/frame/settings/pages/look.js`, `theme-import.js`, `scripts/settings.test.ts`, `scripts/theme-import.test.ts`, `defaults/AGENTS.md` | importação de temas JSON no seletor existente |
| `src/update.rs` | marca: o pacote macOS se chama `Megamind.app` (`PACKED`, `exe_in` → `Contents/MacOS/Megamind`, teste de assinatura e comentários) ; feed padrão `https://megamind.ogtecnologia.com.br/app-releases` |
| `src/main.rs`, `src/update.rs`, `src/update/macos.rs`, `distribution/install.sh`, `scripts/install-macos`, `scripts/test_distribution.py`, `src/SKILL.md`, `defaults/AGENTS.md` | substituição no Mac só após a saída do desktop nativo; veja o limite acima |
| `src/core_bin/cli_link.rs` | marca: o link `~/.local/bin/herdr-app` reconhece `Megamind.app/Contents/MacOS/Megamind` (código e testes) |
| `assets/icons/Megamind.icns` (antes `Herdr.icns`), `herdr-app.ico`, `herdr-ui-icon-clean.png`, `herdr-ui-icon-clean.svg` | marca: Fila (três perfis brancos sobre fundo escuro). `scripts/megamind-icons.py` gera os ícones a partir dos SVGs de `megamind/brand/`, com menos linhas nos tamanhos pequenos. Nomes `herdr-*` mantidos porque `build.rs`, `src/setup.rs` e os scripts os referenciam |
| `scripts/package`, `scripts/install-macos` | marca: bundle `Megamind.app`, executável `Megamind`, `CFBundleName`/`CFBundleDisplayName` `Megamind`, `CFBundleIdentifier` `br.com.ogtecnologia.megamind`, ícone `Megamind.icns`, textos de permissão |
| `megamind/macos-permissions/`, `scripts/mac-permissions`, `scripts/mac-sign`, `scripts/package`, `scripts/install-macos`, `defaults/AGENTS.md` | guia opcional de permissões do `mm-onboard` no Mac. O painel flutuante sobre os Ajustes precisa de AppKit; o executável `MacPermissions` é compilado e assinado dentro do bundle, sem API nova no Herdr. Teste no Mac: `megamind/macos-permissions/tests/check target/mm-access` (inclui prévias sem abrir janelas) |
| `scripts/mac-dmg`, `scripts/mac-notary-test`, `.github/workflows/release.yml` | marca: caminhos `Megamind.app` / `Megamind.dmg` e nome do volume; o destino de upload (feed) não mudou |
| `distribution/install.sh` | marca: instala e procura `Megamind.app`; nome exibido no `.desktop` do Linux e nas mensagens |
| `distribution/install.ps1`, `distribution/uninstall.ps1`, `scripts/install-windows.ps1` | marca: atalho `Megamind.lnk`, `DisplayName` `Megamind` em Aplicativos instalados e mensagens. O binário continua `herdr-app.exe`; a chave do registro (`Uninstall\Herdr`) e o `Publisher` não mudaram |
| `scripts/test_distribution.py`, `scripts/test-uninstall-windows.ps1`, `scripts/fixtures/codesign/*` | testes e fixtures acompanham os nomes acima |
| `README.md` | caminho do app no macOS |
| `defaults/frame/settings/pages/providers.js`, `mm-api.js`, `providers.svg` | Providers lista contas do Agent pelo `mm` local (`agent_providers_v1`); sem credenciais, alterações ou consulta a provedores. |
| `defaults/frame/settings/main.js`, `pages/updates.js`, `component-updates.js`, `scripts/settings.test.ts`, `src/mods/render_tests.rs` | Updates reúne Desktop, mm e Agent. O Desktop usa o updater nativo nas releases. mm usa o instalador oficial com SHA-256 fixado (revisar o script antes de trocar o hash); Agent usa o wrapper oficial e a tag de `active.json` |
| `megamind/mods/mm-projects/mm-bootstrap.js`, `main.js`, `component-updates.js` | mm 0.5.0+ se atualiza sozinho. Um mm mais antigo é trocado uma vez, sem perguntar, pelo instalador oficial com SHA-256 fixado (o mesmo de `component-updates.js`); depois o Desktop não mexe mais no mm. O botão de atualizar o mm chama `mm update` a partir da 0.5.0 |
| `defaults/frame/welcome/main.js` | título "Bem-vindo ao Megamind" (o login virou o mod `mm-onboard`) |
| `defaults/frame/welcome/herdr.png` | Fila compacta nas boas-vindas, nos ajustes e nas novidades; mesma imagem de `megamind/mods/mm-projects/megamind.png` (nome mantido: outros mods o referenciam) |
| `megamind/mods/*` | mods do Megamind (fonte). `scripts/megamind-sync` copia para `defaults/mods` antes do build; `scripts/megamind-dev` exige `HERDR_APP_HOME` de teste inicializado, recusa o perfil real e para quando o manifesto instalado muda |
| `.github/workflows/release.yml` | build no Mac do Gabriel (runner `megamind-mac`) e no Windows de `vars.WINDOWS_RUNNER`; roda `scripts/megamind-sync` antes do build (os mods do Megamind sempre saem atualizados); publica Mac e Windows no feed do megamind-cloud por scp (usuário `appreleases`, secret `APP_RELEASES_SSH_KEY`, variável `APP_RELEASES_HOST`); sem Linux; não espera o `ci.yml` |
| `distribution/install.sh`, `install.ps1` | endereço padrão do feed do Megamind |
| `Cargo.toml`, `Cargo.lock` | versão `<upstream>-megamind.<n>` |
| `defaults/layouts/megamind.json`, `src/window.rs`, `src/mods/render_tests.rs` | layout oficial só na primeira escolha, registro na lista existente, sem mudar a recuperação `main`. Referência visual: [Omarchy](https://github.com/shafiqimtiaz/herdr-omarchy). Composição própria com os mods instalados; sem dependência, atualizador, atalhos ou leitor de credenciais do Omarchy. |
| `megamind/mods/mm-desk`, `megamind/mods/mm-space`, `defaults/mods/sheet-tabs/main.js`, `defaults/mods/sheet-side/main.js` | barra compacta, rodapé, miniatura e fundo Dusk originais; `props.desk` reúne Files, Changes e Megamind num painel com seleção própria por espaço, sem duplicar controles. A lateral mantém Spaces e Agents. O botão de pasta abre `mm-projects` como diretório; o bloco `megamind` sem largura mantém o catálogo e os participantes ativos mesmo com o diretório fechado. `main` conserva o Projects na lateral. |
| `defaults/frame/settings/pages/look.js`, `scripts/settings.test.ts` | Minimal segue a paleta. Images (`dusk` por compatibilidade) usa `layout.set` para salvar a imagem do `desk`, da coleção original em `mm-desk` ou escolhida com `pickFiles`, sem copiar arquivos pessoais. Custom grava `colors.mm_desk`. Mesma geometria quadrada em todos os temas. |
| `defaults/mods/files/main.js`, `defaults/mods/changes/main.js` | `props.panel` habilita o botão de recolher no próprio painel do Megamind. |
| `defaults/layouts/main.json` | bloco `megamind` (mod `mm-projects`) entre Spaces e Agents; coluna `space-side` (mod `mm-space`, 300 px) à direita; `tabs-row` com o botão `mm-space-toggle` no fim das abas; `work-bottom` com 32 px e o bloco `usage` (mod `mm-usage`, uso das contas Claude e Codex); `min` em `megamind` (38) e `agents` (40) para um divisor não cobrir o título de um bloco recolhido |
| `src/mods.rs` | em `#[cfg(test)]`, `readTextFile` roda síncrono (sem `std::thread::spawn`) para mods do `main.json` não acordarem o `TestScheduler` do GPUI de outra thread; produção inalterada |
| `src/window.rs`, `src/window/stack_drag.rs` | somente na coluna `sidebar-lists` com `spaces`, `megamind` e `agents` nessa ordem, um divisor arrastado além do mínimo de um bloco empurra os blocos seguintes (pilha) em vez de parar ou cobrir um bloco recolhido; em `window.rs` só `mod stack_drag;` e uma linha em `drag_to`. Pares com espaço seguem o arraste do upstream |
| `defaults/mods/sheet-side/main.js`, `megamind.svg` | o + de Spaces abre `mm-new-space` em vez de `space.new`; a marca Fila da busca não tem fundo e segue a cor do tema; clicar em "Agents" recolhe o bloco `agents` até o título (`foldAgents`) |
| `defaults/mods/sheet-side/spaces.js` | `people()`: uma linha de bolinhas com as iniciais de quem está em cada space, embaixo dele, lidas de `shared("space.people")` (publicado por `mm-projects`); `main.js` alterna Spaces e Shared, sem empilhar as duas listas. `mm.teamSpaces` é a lista de `spaces_list` por empresa/ID, com a mesma marca de space. Um vínculo confirmado seleciona o workspace local; `mm-new-space/team.js` confirma os demais sem alterar branches. Já o `+` no fim abre o popup de `mm-space` que confirma o destino antes de copiar um link de convidado de 1 dia (`props.share`) |
| `defaults/mods/confirm/main.js` | ao fechar um space compartilhado que é seu (`mm.teamSpaces`, `mine`), o diálogo de fechar oferece **Keep for team** ou **Delete on server**. O apagar só entra na fila `shared("mm.spaceRemovals")`; quem chama o `mm` é o `mm-projects` (`removal.js`). Outros diálogos ficam iguais ao upstream |
| `defaults/mods/sheet-side/spaces.js`, `main.js` | **Shared** mostra só spaces de outros donos. Os seus sem space local ligado ficam em Spaces, em **Not open here**, com Open e Delete (confirmação na própria linha). Space seu sem agente, convidado ou mensagem há 3 dias (`last_active_at` do hub) mostra **Archive**: para de compartilhar e o space fica aqui como Only me |
| `defaults/AGENTS.md`, `src/SKILL.md` | instruções das contas, painel e atualizações do fork |
| `scripts/windows-runner-setup.ps1` | prepara o runner Windows próprio |
| `.github/workflows/ci.yml`, `scripts/megamind-regression.mjs`, `src/mods/render_tests.rs` | verificação das cópias e regressões de isolamento, popup, consumo e catálogo parcial |
| `src/window/workspace.rs`, `src/window/workspace_test.rs`, `src/window.rs`, `src/mods.rs`, `src/hc.rs` | Só o lançamento nativo conhece o ID local antes de iniciar o shell e cobre também `tab.new`, `pane.split` e `terminal.open`. O adaptador privado de `mm-new-space` usa o lançamento normal, passa `MEGAMIND_SPACE` no `env` de `terminal.run` e devolve o ID confirmado. Sem comando, API compartilhada, modelo, configuração de shell ou mudança de herdr-core. |
| `defaults/mods/sheet-side/agents.js`, `sessions.js`, `main.js`, `scripts/default-layout-storage.test.ts`, `src/mods/render_tests.rs` | sessões abertas por outras: filhos herdr-core recuados como antes, mais o grupo **Background** (terminais vivos sem painel e sem pai listado; clique = `terminal.peek`, x = `terminal.kill`) e as sessões que o `mm` roda sem terminal (`GET /v1/local/sessions`, `visibility: background`), recuadas sob quem abriu, com `POST …/surface` (abre `pi --session <id>` numa aba) e `…/close`. Contagem de Agents inclui ajudantes; pai parado com ajudantes trabalhando mostra o spinner |
| `megamind/mods/mm-space/main.js`, `personal.js` | handle `personal_spaces` do `mm`: os conectores do dono (o Duet) listam, criam, renomeiam, apagam e mudam a visibilidade (Só eu ↔ Space da empresa, via proxy do `mm`) dos spaces deste computador pela área pessoal; responde em `/v1/device-commands/{id}/result` com `data` |
| `megamind/mods/mm-space/main.js`, `inbox.js` | handle `session_open` do `mm`: a sessão sem pai vai para uma aba do space ligado à pasta ou ao projeto (o `mm` roda o terminal com `herdr.space`), senão `no_space` → Background |
| `defaults/mods/sheet-side/spaces.js`, `megamind/mods/mm-space/work.js` | **Work** consulta a atividade autorizada do space em memória. Não usa o quadro do projeto nem persiste metas e tarefas. |

## Marca do Desktop

A matriz é **Fila** em `megamind/brand/bloco/simbolo/bloco-branco.svg`. Os nomes `bloco-*` foram mantidos no kit. As versões `fila-medio.svg` e `fila-compacto.svg` preservam os três perfis em tamanhos menores. Spectrum é arte de apoio, não ícone do app.

Para regenerar os ícones: `uv run scripts/megamind-icons.py`, depois `scripts/megamind-sync` e `scripts/megamind-sync --check`. Versione os arquivos gerados. O build usa esses arquivos diretamente, sem depender de Python para renderizar as imagens.

## Validação do fork

- Rode `scripts/megamind-sync` depois de editar os mods e versione as cópias. `--check` compara inclusive arquivos novos; o CI, `scripts/package` e `scripts/install-macos` recusam cópias divergentes. `dev/` e arquivos de IDE não são distribuídos.
- Rode `node --import ./megamind/mods/mm-space/dev/shims.mjs scripts/megamind-regression.mjs` e `node --test megamind/mods/mm-projects/dev/recovery.test.mjs` (Node 22.15+). Sem logins reais.
- A versão do `mm` com `usage_v1` e `account_outbox_v1` deve sair antes do Desktop. Se essas capacidades estiverem ausentes, o app não usa credenciais de terceiros nem exibe a fila não filtrada.
