# Megamind no app: estado

O que a camada Megamind (mods em `megamind/mods/`) já faz, o que falta e quem está fazendo.

## Princípio

O `mm` faz o login no Megamind e guarda as credenciais. Os mods de onboarding, projetos, spaces e chat usam apenas a API local do `mm`, com as credenciais que ele fornece. Nenhum mod guarda tokens nem implementa login próprio.

A customização do Megamind fica nos mods. Fora deles, o app acompanha o upstream do Herdr para continuar recebendo atualizações.

## Pronto

- `mm-projects`: seção Projetos entre Spaces e Agents, com o ícone de cada empresa vindo do GitHub e o status dos agentes por projeto. Clicar num projeto abre o diálogo de novo space. Publica o catálogo em `shared("mm.catalog")`.
- `mm-new-space`: o diálogo "Novo space" (nome, projeto, branch, quem vê). A branch padrão é `main`, que usa a própria pasta do projeto. Outra branch cria um worktree. O + de Spaces também abre esse diálogo.
- `mm-space`: a coluna da direita é o chat do Megamind (protótipo `megamind/prototypes/megamind-chat.html`). Filtro por empresa; por empresa, o geral, os spaces e as pessoas (presença e agentes). As mensagens saem como a pessoa; os pedidos entram na conversa com a pessoa (Aprovar/Recusar/Responder/Concluir, resposta em um passo) e "Ask their agent" cria um pedido para ela; "Seus agentes" junta os pedidos dos seus próprios agentes. Space Pass: convidar para um space (link de uso único, revogar), entrar com um link, sair; convidados aparecem com o selo "guest". A conversa ocupa a coluna toda, com voltar. Usa as rotas `/v1/companies/{slug}` (no ar em ARCA e Omni, mm ≥ 0.3.2), abre do cache e lê pouco: uma chamada por empresa a cada 5 s. Quando chega algo para você, o `mm` avisa o app (`inbox_open`) e o mod abre o agente num space do projeto, sozinho. Contrato em `megamind/wiki/contrato-hub.md`; teste de ponta a ponta em `megamind/mods/mm-space/dev/e2e.py`.
- `mm-onboard`: depois do login, mostra os projetos das empresas da conta encontrados neste computador (busca do `mm` em `dry_run`). A pessoa marca as pastas a registrar e os clones a fazer na pasta padrão de cada empresa; após a confirmação, o `mm` gera o plano, clona e registra. Nenhuma pasta é movida. O `api.json` segue `MEGAMIND_HOME` ou `~/.config/megamind`, com os separadores do sistema (Windows incluído).
- `mm-projects`: clicar em "Projects" recolhe a seção (o bloco encolhe até o título e lembra a escolha). O ícone de pasta ao lado das empresas mostra os projetos **pessoais**: pastas deste computador fora das empresas, guardadas em `data/mm-personal.json` do app ("Add folder…"). Em Personal, "Spaces without a project" lista os spaces locais cuja pasta não está em nenhum projeto, com "+ Project" para vinculá-los; o ícone de pasta ganha um ponto quando há algum.
- Textos dos mods `mm-onboard`, `mm-projects` e `mm-new-space` em inglês, como o resto do app (decisão do Gabriel; `PRODUCT.md` também em inglês).
- Revisão visual (protótipo `megamind/prototypes/ui-pass.html`, aprovado): Projects com chips de empresa em cor cheia e selo com o que precisa de você, linhas sem bolinha vazia, aviso com "Sign in" quando sem conta, "Save as project"; onboarding sem rótulo acima do título, ação como etiqueta, visto de verdade, contagem por empresa e botão "Set up N projects" (confirmação só quando há clone); New space com descrição curta e "Who sees it" num seletor de duas opções; pessoas do space com "+N" depois de 9.
- Uso das contas (`mm-usage`), como a barra do Orca: no rodapé da área de trabalho, "0% 5h · 81% wk" por conta, com uma barra para a janela mais apertada e botão de atualizar (a cada 5 min). Claude lê o token do Keychain (`Claude Code-credentials`) ou `~/.claude/.credentials.json` e chama `api.anthropic.com/api/oauth/usage`; Codex lê `~/.codex/auth.json` e chama `chatgpt.com/backend-api/wham/usage`. O token é lido a cada atualização e não é guardado. Conta sem login não aparece. Não testado no Windows; `CLAUDE_CONFIG_DIR` e `CODEX_HOME` ainda não são lidos.
- Release: `v0.1.21-megamind.1` saiu com cópias antigas dos mods (`defaults/mods` não sincronizado). Agora `defaults/mods` está sincronizado no git e o `release.yml` roda `scripts/megamind-sync` antes do build (sem `dev/`).
- Projects e Agents recolhidos: o estado vem da altura real do bloco (≤ 48 px), não de uma flag; arrastar o divisor e abrir o bloco mostra a lista em vez de espaço vazio. O layout tem `min` nos dois blocos, então o divisor para no título em vez de cobri-lo. Arrastar um divisor além do mínimo de um bloco empurra os blocos seguintes, como uma pilha (`src/window/stack_drag.rs`, exceção no FORK.md; testes `stack_drag` e os de arraste do upstream passam). Vale a partir do próximo build do app.
- Cliente comum: `mm-onboard`, `mm-projects` e `mm-new-space` usam o mesmo `mm.js` (cópias idênticas: cada mod é uma raiz de módulo). Ele tem o cliente do `mm` local, as regras de caminho (Windows incluído) e os projetos pessoais. `mm-projects` lê o estado da janela uma vez por render (3 chamadas ao app em vez de ~100), pede os projetos das empresas em paralelo e só a cada 2 min, ou ao clicar numa empresa, ao terminar o onboarding ou quando muda a lista de empresas (status e sessões seguem a cada 15 s). Os projetos da ARCA levam ~250 ms no `mm`, que confere cada pasta.
- `mm-new-space`: lembra o último projeto e a opção Compartilhado/Só eu. "Outra pasta neste computador…" cria um space em qualquer pasta, que vira projeto pessoal; pasta sem git abre o space ali mesmo.
- Barra lateral (`sheet-side`, exceção no FORK.md): clicar em "Agents" recolhe a seção. Cada space de projeto de empresa mostra embaixo dele uma linha só de bolinhas com as iniciais de quem está nele (hoje, só você) (de `shared("space.people")`, publicado por `mm-projects`); as outras pessoas entram na mesma lista quando o hub tiver o roster do space.
- `mm-space-toggle`: o botão do painel da direita, no fim da barra de abas.

## Fazendo

- **Hub: chat como pessoa e spaces compartilhados** (agente em segundo plano no repositório `megamind`, branch `feat/mm-chat-api`, relatório em `REPORT-mm-chat.md`). Precisa de deploy nos hubs antes de funcionar para os outros.

## Falta

- Chat e spaces no hub: fazer deploy de `feat/mm-chat-api` em cada empresa (até lá, o painel mostra "Ainda não disponível neste hub"). Falta no servidor: criar um pedido para o agente de outra pessoa pelo app (a chave "Pedir ao agente dele" do protótipo) e postar no geral pelo app. Falta na esquerda: os rostos de quem está em cada space e a ordem por atividade (é o mod `sheet-side`).
- Updater apontando para o feed próprio, `release.yml`, assinatura no Mac, build no Windows, instalador.
