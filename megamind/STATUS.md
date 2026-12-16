# Megamind no app: estado

O que a camada Megamind (mods em `megamind/mods/`) já faz, o que falta e quem está fazendo.

## Princípio

O `mm` faz o login no Megamind e guarda as credenciais. Os mods de onboarding, projetos, spaces e chat usam apenas a API local do `mm`, com as credenciais que ele fornece. Nenhum mod guarda tokens nem implementa login próprio.

A customização do Megamind fica nos mods. Fora deles, o app acompanha o upstream do Herdr para continuar recebendo atualizações.

## Spaces compartilhados soltos (próxima versão)

- O vínculo space local → hub fica em `shared("mm.spaces")` por ID local. Vínculos antigos por pasta migram para o ID assim que são confirmados (antes, renomear o space perdia o vínculo: foi o caso de go-live e go-live-tests em 14/12).
- **Not open here** em Spaces: seus spaces do hub sem space local ligado. Open religa (inclusive a um space local de mesmo nome no checkout, com confirmação) ou abre um novo; Delete apaga do hub para todos. Shared lista só os dos outros.
- Fechar um space compartilhado seu pergunta Keep for team / Delete on server. O apagar passa pela fila `mm.spaceRemovals`, executada pelo `mm-projects` com a conta que pediu (pedido de outra conta ou com mais de 10 min é descartado). Só o dono apaga; recusa vira aviso e o space continua listado.
- **Archive**: hub com `last_active_at` (criação, última mensagem do canal do space, último agente ligado) e nenhum agente ou convidado há 3 dias. Hub antigo: sem sugestão.

## Próxima versão (sessões visíveis)

- **Agents** mostra toda sessão aberta por outra, logo abaixo de quem a abriu, com estado (trabalhando, parada, terminou). Com o `mm` 0.4.0, `session_start` e as aberturas do hub viram terminais do herdr-core (nunca mais headless escondidos quando há Desktop): filhos do terminal de origem, ou uma aba do space ligado à pasta/projeto (`session_open`), ou o grupo **Background**. Clique mostra a conversa (peek: manter como aba, fechar); sessões sem terminal abrem numa aba normal (`pi --session <id>`).
- O `mm` fecha sozinho o filho que entregou e ficou 30 min parado (`MEGAMIND_CHILD_IDLE_CLOSE`), e os filhos parados quando o pai fecha. Manter como aba impede o fechamento automático. O histórico continua retomável.

## Desktop 0.3.2

- **Spaces | Shared** alterna a lista de trabalho e os spaces da empresa, por ID, como em `spaces_list`. O clique seleciona o workspace vinculado ou pede confirmação para entrar e abrir um terminal local. Sem checkout, oferece a pasta pessoal, sem associá-la ao projeto para pedidos de agentes. Conversas continuam no painel Megamind.
- **Shared → Work** mostra aos membros os agentes do space, o objetivo compartilhado e as tarefas em andamento ou bloqueadas. Requer `space_sessions_v1` no mm e no hub e um Agent compatível. Novos terminais de um checkout vinculado recebem o destino exato. Em terminais antigos, abra uma nova aba. Nem pasta nem branch determinam o destino. O Agent atualiza o resumo com `space_work`; não há cópia automática de tarefas pessoais.

## Desktop 0.3.1

- **Spaces → Shared ↓**: `mm-projects` lê `/spaces` a cada 15 s. Nos layouts Megamind e main, `sheet-side` lista os spaces compartilhados por empresa, mesmo sem checkout. Os já vinculados aparecem na linha local, com os membros. O painel Megamind confirma `Join space` antes de pedir `/spaces/{id}/join`; `Chat` abre a conversa de quem já entrou. Não cria terminais nem compartilha arquivos. O `+` ao lado das iniciais continua sendo para convidados.

## Desktop 0.3.0

- Fila é a marca oficial. O layout `megamind` abre por padrão em perfis novos; os existentes mantêm a escolha. `main` permanece disponível.
- No Megamind, Projects fica ao lado da busca. Files, Changes e chat compartilham um painel por space. Em Settings → Look ficam os temas Megamind Light e Dark, o espaçamento e o fundo independente (Minimal, 11 imagens ou arquivo próprio).

## Desktop 0.2.0

- A entrada distingue instalação, serviço local, login e o estado de cada equipe. O link de convite por e-mail funciona mesmo se o site antigo ainda não tiver `/app`. Projetos usa somente equipes utilizáveis e preserva a recuperação de pastas por conta.
- Settings → Providers lista contas do Agent via `agent_providers_v1` do `mm` 0.3.7, sem alteração de credenciais. O guia opcional do macOS depende do helper nativo do pacote.
- Para desenvolvimento: nunca espelhar fontes no perfil real. `scripts/megamind-dev` exige `HERDR_APP_HOME` separado.

## Pronto

- `mm-projects`: no layout `main`, seção Projetos entre Spaces e Agents, com o ícone de cada empresa vindo do GitHub e o status dos agentes por projeto. Clicar num projeto abre o diálogo de novo space. Publica o catálogo em `shared("mm.catalog")`.
- `mm-new-space`: o diálogo "Novo space" (nome, projeto, branch, quem vê). A branch padrão é `main`, que usa a própria pasta do projeto. Outra branch cria um worktree. O + de Spaces também abre esse diálogo.
- `mm-space`: a coluna da direita é o chat do Megamind (protótipo `megamind/prototypes/megamind-chat.html`). Filtro por empresa; por empresa, o geral, os spaces e as pessoas (presença e agentes). As mensagens saem como a pessoa; os pedidos entram na conversa com a pessoa (Aprovar/Recusar/Responder/Concluir, resposta em um passo) e "Ask their agent" cria um pedido para ela; "Seus agentes" junta os pedidos dos seus próprios agentes. "For you" no topo: pedidos esperando e respostas dos seus agentes que saem sozinhas em 30 s (`outbox_v1`, Auto-reply ligado). Space Pass: o + na lista Spaces confirma a empresa, o projeto e o space antes de copiar um link de convidado de 1 dia; as bolinhas mostram os membros reais; entrar com um link, sair, revogar; convidados aparecem com o selo "guest". Se o mm perder o login, "Sign in again". A conversa ocupa a coluna toda, com voltar. Usa as rotas `/v1/companies/{slug}` (no ar em ARCA e Omni, mm ≥ 0.3.2), não restaura conversas de disco e valida a conta a cada ciclo de 5 s. A leitura que falhou é repetida sem marcar a conversa como lida. Quando chega algo para você, o `mm` avisa o app (`inbox_open`) e o mod abre o agente num space do projeto, sozinho. Contrato em `megamind/wiki/contrato-hub.md`; teste de ponta a ponta em `megamind/mods/mm-space/dev/e2e.py`.
- `mm-onboard` no macOS: **Mac permissions → Set up…** no login e na escolha de projetos abre um guia nativo opcional para o Megamind e o CuaDriver do Agent. O guia abre o painel de controle ou gravação de tela nos Ajustes, mostra o `.app` correspondente para arrastar e consulta a permissão sem concedê-la. Requer o `MacPermissions` no pacote do app; só copiar os mods não basta.
- `mm-onboard`: depois do login, mostra os projetos das empresas da conta encontrados neste computador (busca do `mm` em `dry_run`). A pessoa marca as pastas a registrar e os clones a fazer na pasta padrão de cada empresa; após a confirmação, o `mm` gera o plano, clona e registra. Nenhuma pasta é movida. O `api.json` segue `MEGAMIND_HOME` ou `~/.config/megamind`, com os separadores do sistema (Windows incluído).
- `mm-projects`: clicar em "Projects" recolhe a seção (o bloco encolhe até o título e lembra a escolha). O ícone de pasta ao lado das empresas mostra os projetos **pessoais**: pastas deste computador fora das empresas, guardadas em `data/mm-personal.json` do app ("Add folder…"). Em Personal, "Spaces without a project" lista os spaces locais cuja pasta não está em nenhum projeto, com "+ Project" para vinculá-los; o ícone de pasta ganha um ponto quando há algum.
- Textos dos mods `mm-onboard`, `mm-projects` e `mm-new-space` em inglês, como o resto do app (decisão do Gabriel; `PRODUCT.md` também em inglês).
- Revisão visual (protótipo `megamind/prototypes/ui-pass.html`, aprovado): Projects com chips de empresa em cor cheia e selo com o que precisa de você, linhas sem bolinha vazia, aviso com "Sign in" quando sem conta, "Save as project"; onboarding sem rótulo acima do título, ação como etiqueta, visto de verdade, contagem por empresa e botão "Set up N projects" (confirmação só quando há clone); New space com descrição curta e "Who sees it" num seletor de duas opções; pessoas do space com "+N" depois de 9.
- Uso das contas (`mm-usage`): consulta a API local `GET /v1/usage` e troca de conta em `POST /v1/usage/switch`. Sem leitura de credenciais de provedores nem persistência do resultado pelo mod. A conta do Agent é do perfil local da máquina. O botão Claude de Projects permite dar nome ao login atual ou iniciar `mm usage login` em terminal local, sem substituir o ativo. Se houver divergência no perfil, confira `/accounts` no Agent antes de trocar. No Mac, com `MM_RESOURCE_GOVERNOR=1`, a barra mostra também os jobs locais ativos e em espera de `mm top --json` (só enquanto visível; sem `mm top`, nada aparece).
- Isolamento: o catálogo é invalidado em troca de conta e logout. Os IDs locais dos spaces e o ID da conta determinam `mm.spaces`; pastas antigas só vinculam um hub quando a origem é inequívoca e a conta é confirmada. Sem confirmação do hub, a criação compartilhada não declara sucesso: escolha Only me para abrir localmente. Projetos pessoais são do computador, não da empresa. O arquivo inválido é preservado na gravação.
- Release: `v0.1.21-megamind.1` saiu com cópias antigas dos mods (`defaults/mods` não sincronizado). Agora `defaults/mods` está sincronizado no git e o `release.yml` roda `scripts/megamind-sync` antes do build (sem `dev/`).
- Projects e Agents recolhidos: o estado vem da altura real do bloco (≤ 48 px), não de uma flag; arrastar o divisor e abrir o bloco mostra a lista em vez de espaço vazio. O layout tem `min` nos dois blocos, então o divisor para no título em vez de cobri-lo. Arrastar um divisor além do mínimo de um bloco empurra os blocos seguintes, como uma pilha (`src/window/stack_drag.rs`, exceção no FORK.md; testes `stack_drag` e os de arraste do upstream passam). Vale a partir do próximo build do app.
- Cliente comum: `mm-onboard`, `mm-projects` e `mm-new-space` usam o mesmo `mm.js` (cópias idênticas: cada mod é uma raiz de módulo). Ele tem o cliente do `mm` local, as regras de caminho (Windows incluído) e os projetos pessoais. `mm-projects` lê o estado da janela uma vez por render (3 chamadas ao app em vez de ~100), pede os projetos das empresas em paralelo e só a cada 2 min, ou ao clicar numa empresa, ao terminar o onboarding ou quando muda a lista de empresas (status e sessões seguem a cada 15 s). Os projetos da ARCA levam ~250 ms no `mm`, que confere cada pasta.
- `mm-new-space`: lembra o último projeto e a opção Compartilhado/Só eu. "Outra pasta neste computador…" cria um space em qualquer pasta, que vira projeto pessoal; pasta sem git abre o space ali mesmo.
- Barra lateral (`sheet-side`, exceção no FORK.md): clicar em "Agents" recolhe a seção. Cada space de projeto de empresa mostra embaixo dele uma linha de iniciais do roster confirmado (`shared("space.people")`, publicado por `mm-projects`).
- `mm-space-toggle`: o botão do painel da direita, no fim da barra de abas.

## Publicação e validação

- As versões públicas `mm 0.3.7` e Desktop `0.2.0` incluem as correções da auditoria. Atualize primeiro o `mm` (`usage_v1` e `account_outbox_v1`), depois o Desktop. Sem essas capacidades, consumo e fila de respostas não são consultados. O login interativo continua sendo do `mm`/Agent.
- Testar a troca interativa de uma conta de teste e o fluxo de convidado em macOS e Windows antes de publicar. Não usar perfis reais para testes automáticos. Ver `FORK.md` para os comandos de regressão.
