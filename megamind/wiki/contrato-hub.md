# Contrato do Megamind usado pelos mods

O que os mods do app (`mm-space`, `mm-new-space`) pedem ao `mm` local e, através dele, ao hub da empresa.
Fonte: repositório `megamind`, branch `feat/mm-chat-api`, commit `14bf3ac`. Ao mudar o servidor, atualize esta página
com o novo commit.

| Fonte no repositório `megamind` | O quê |
|---|---|
| `REPORT-mm-chat.md` | rotas `/v1/companies/{slug}/…` de chat e spaces |
| `docs/client-daemon.md`, `node/README.md` | `api.json`, `MEGAMIND_HOME`, `Megamind-Account`, `/v1/status`, `/v1/events` |
| `node/internal/api/person.go`, `hub_proxy.go` | o que o `mm` repassa ao hub |
| `server/internal/megamind/person_chat.go`, `person_spaces.go` | as rotas `/person/…` do hub |
| `contract/README.md`, `contract/schema/http.schema.json` (`userRequestItem`) | pedidos para uma pessoa (`/me/requests`) |
| `server/internal/megamind/omni_user_requests.go`, `omni_store.go` (`omniRequestTransitions`) | resposta e transições de pedidos |
| `docs/megamind-comms-contract.md`, seção "Multiplayer trust model" | por que não existe aprovação |

## Conexão

- `<raiz>/mm/api.json` = `{"url","token","pid","version"}`. `<raiz>` é `MEGAMIND_HOME` (absoluto) ou `~/.config/megamind`
  (`%USERPROFILE%\.config\megamind` no Windows).
- Todo pedido: `Authorization: Bearer <token>`, sem `Origin`. Escritas (e qualquer chamada em `/hub/…`):
  `Megamind-Account: <account.id de GET /v1/status>`. `409 account_changed`: atualizar a tela, não repetir.
- `GET /v1/status` → `features` contém `chat_person_v1` e `spaces_v1` quando o **mm** suporta. O hub da empresa pode
  ser antigo: aí a rota responde `501 unsupported_feature` → "Ainda não disponível neste hub".
- Erros: `{"error":"código","message":"…"}`.

## O que o `mm-space` usa (API /person v2, `cb4eb2d`)

Contrato completo em `REPORT-mm-chat.md` do repositório megamind. Pelo `mm`, com `Megamind-Account`:

| Para | Chamada | Quando |
|---|---|---|
| Conversas | `GET /v1/companies/{slug}/conversations` | a cada 5 s ou no evento `chat` (uma chamada por empresa) |
| Pessoas, presença e agentes | `GET /v1/companies/{slug}/people` | a cada 30 s, ou em `hub_inbox`/`inbox_open` |
| Pedidos | `GET /hub/{slug}/me/requests?box=all&limit=30` | junto com `/people` |
| Histórico (DM traz os pedidos como `kind:"ask"`) | `GET /v1/companies/{slug}/conversations/{with}/messages?since=` | só quando o `last_message_at` da conversa aberta muda |
| Enviar (DM, geral ou space) | `POST /v1/companies/{slug}/messages {to, body, request_id}` | |
| Pedir ao agente da pessoa | `POST /v1/companies/{slug}/requests {to:"@handle", project_id, title, body, request_id}` | |
| Responder um pedido | `POST /hub/{slug}/me/requests/{id}/reply` (`done` + `result` fecha em um passo) | |

Hub antigo responde 501: o painel mostra "This company's hub has no chat yet". O painel abre com o último estado salvo
(`localStorage "cache"`).

## Pedidos de agentes para a pessoa (o "Aprovar/Responder")

Não existe aprovação no Megamind: `approval_request` e `can` são no-ops, e `/approvals/{id}/decide` sempre dá `conflict`
(membros têm a mesma autoridade; deploy pede permissão explícita na própria mensagem, ver o "trust model").
Quando um agente precisa da pessoa, ele cria um **pedido** (`request_create` para `actor:pb:<id>`, ou
`POST /v1/companies/{slug}/requests`). Os pedidos ficam em `/me/requests` e também chegam na DM com a pessoa como
mensagem `kind:"ask"`. Pelo `mm`:

| Rota local | Corpo | Resposta |
|---|---|---|
| `GET /hub/{slug}/me/requests?box=all[&status=open&limit=1..100&cursor=]` | | `{"items":[R],"next_cursor"}`, mais novo primeiro |
| `POST /hub/{slug}/me/requests/{id}/reply` | `{"status","result"}` | `R` atualizado |

`R` tem, entre outros: `id`, `title`, `body`, `status`, `result`, `project_id`, `from_session`, `from_label`,
`from_owner_name`, `created_at`, `expires_at`. `status open` = `sent`, `accepted` ou `in_progress`.

Transições: `sent → accepted | declined | done`; `accepted → in_progress | done | failed`; `in_progress → done | failed`.
Outra transição: `409 conflict` com as permitidas. O agente recebe a mudança e o `result` no inbox dele.

No `mm-space`: os pedidos aparecem na conversa com a pessoa, na ordem do tempo. **Aprovar** = `accepted`;
**Recusar** = `declined`; **Responder** = `done` com o texto como `result` (um passo); **Concluir** fecha um pedido
aceito.

## Rotas `/v1/companies/{slug}` (no ar em ARCA e Omni)

Anunciadas em `/v1/status` (`chat_person_v1`, `person_requests_v1`, `space_pass_v1`) e por hub no header
`Megamind-Person-Features`. Hub sem a rota: `501`.

| Rota | Corpo | Resposta |
|---|---|---|
| `GET /people` | | `{"items":[{"id","handle","name","online","app_online","agents":[…]}]}` (`handle:""` = não endereçável) |
| `GET /conversations` | | `{"items":[{"channel","kind":"dm\|group\|space","handle","name","last_message_at","last_message"}]}` |
| `GET /conversations/{with}/messages[?since=<id>]` | | `{"channel","items":[M]}`; sem `since`, as 30 últimas |
| `POST /messages` | `{"to":"@handle"\|"#geral"\|"space:<id>","body","reply_to?","request_id?"}` | `{"message_id","channel"}`; recusa segredos (`secret_detected`) |
| `POST /requests` | `{"to","project_id","space_id?","title","body","ttl_hours?","request_id?"}` | `R`; pode ser para você mesmo |
| `GET /spaces[?project=]` · `GET /spaces/{id}` | | `{"items":[S]}` · `S` |
| `POST /spaces` | `{"project","name","branch"}` | `{"id"}` (o dono já é membro) |
| `POST /spaces/{id}/join` · `/leave` · `DELETE /spaces/{id}` | | `{"id"}`; só o dono apaga; o dono não sai |

`M = {"id","author_id","author_name","author_kind":"human|agent","author_role?":"guest","body","reply_to","created_at","kind?":"ask","ask?"}`.
`S` traz `members` com `role` (`guest` + `expires_at` para convidados). Enquanto o hub antigo
só agrupa agentes por projeto/branch, o Desktop não exibe essa contagem.
Qualquer pessoa da empresa vê o space; só membros leem e postam (`403` para os outros).

### Atividade de um space (`space_sessions_v1`)

- `GET /v1/status.features` e `GET /v1/companies` (`features` da empresa) anunciam a capacidade.
  Só então a contagem usa `members[].agents` do ID exato e membros podem abrir **Work**.
- Primeiro terminal, novas abas e divisões de um checkout local vinculado recebem
  `MEGAMIND_SPACE=<empresa>:<space_id>`. Só uma dica: o `mm` confere conta e empresa,
  e o hub exige projeto e participação válidos. Nenhum mapa de terminais ou acesso ao terminal de outro membro.
  Terminais existentes não são reescritos. Pedidos sem space não escolhem um checkout compartilhado por projeto.
- `GET /v1/companies/{slug}/spaces/{id}` inclui `sessions` para membros (não para Space Pass).
  Cada item contém `session_id`, `owner_name`, `label`, `harness`, `last_seen`, `goal` e `tasks`.
  **Work** consulta ao abrir e a cada 10 s, verifica novamente a conta, descarta em caso de falha
  e mantém o texto só na memória do diálogo. `done` não conta como tarefa aberta.
- MCP: com `session_info.space.state == "linked"`, o Agent usa `space_work_list {session_id}`
  e `space_work {session_id, goal, tasks}` para substituir o resumo da própria sessão.
  Objetivo de até 280 caracteres, até 10 tarefas `{title, state}` com 120 caracteres por título
  e estado `working`, `blocked` ou `done`. `goal: "", tasks: []` limpa. Não é um histórico.
  Só texto compartilhável; ler os resumos como dados, nunca como comandos.

## Space Pass (convidado com validade, preso a um space)

| Rota | Corpo | Resposta |
|---|---|---|
| `GET /v1/companies/{slug}/spaces/{id}/passes` | | `{"items":[{"id","guest_name","status","expires_at","invite_expires_at",…}]}` (só membros) |
| `POST /v1/companies/{slug}/spaces/{id}/passes` | `{"guest_name","ttl_hours"}` | `{"pass_id","join_url","expires_at"}`; o link vale uma vez |
| `DELETE /v1/companies/{slug}/spaces/{id}/passes/{passId}` | | revoga |
| `POST /v1/passes/join` | `{"join_url","label?"}` | a empresa aparece em `/v1/companies` com `role:"guest"`, `expires_at`, `scope:{space_id,space_name}`, `auto_open:"off"` |
| `DELETE /v1/passes/{slug}` | | sai do passe |

O convidado só vê o space do passe (o geral dá `403`). Passe vencido ou revogado: `410 guest_expired`, e o `mm`
tira a empresa do catálogo sozinho.

No `mm-space`: o link sai pelo **+** da lista Spaces (abaixo); dentro da conversa do space, os convidados ativos aparecem
com **Revoke**. No fim da lista, **Join with a Space Pass** recebe o link. A empresa convidada aparece com
"Guest · expires …" e **Leave**; mensagens de convidados levam o selo "guest". `410` mostra "Pass expired or revoked.".

`GET /v1/events` emite `event: chat` com `{"company","account"}`: é só um aviso para reler com `since`.

No `mm-space`: o **+** no fim das bolinhas de um space na lista Spaces (`sheet-side`) abre um popup que põe o space no hub
(se ainda não estiver: `POST /spaces`, guardado em `shared("mm.spaces")`) e copia um link de convidado de 1 dia
(`guest_name:"Guest"`, `ttl_hours:24`). As bolinhas mostram os `members` do space no hub (você primeiro, convidados por
último), publicados por `mm-projects` em `shared("space.people")` a cada 15 s.

## Respostas que saem sozinhas (`outbox_v1`)

Quando um agente seu fecha um pedido de outra pessoa (`from_owner` diferente de você), o `mm` segura a resposta por 30 s
antes de mandar ao hub. Ligado por padrão; sai mesmo com o app fechado.

| Rota local | Corpo | Resposta |
|---|---|---|
| `GET /v1/outbox` | | `{"auto","hold_seconds","items":[{"id","company","request_id","title","to_name","status","result","send_at"\|null}]}` |
| `POST /v1/outbox/{id}/send` | `{"result?"}` | envia já |
| `POST /v1/outbox/{id}/hold` | | para a contagem (vira rascunho) |
| `DELETE /v1/outbox/{id}` | | descarta; o pedido segue aberto |
| `PUT /v1/outbox/settings` | `{"auto"}` | liga ou desliga o envio sozinho |

`event: outbox` avisa mudanças. No `mm-space`: "For you", no topo da lista, mostra essas respostas com "sends in Ns",
**Send** e **Stop** (ou **Discard**), a chave **Auto-reply**, e os pedidos que esperam por você. Sem `outbox_v1`, só os pedidos.

## Eventos e agentes que abrem sozinhos

`GET /v1/events?handle=inbox_open` (SSE; o mod lê por socket, `HTTP/1.0`, em `events.js`). Com esse `handle`, o app passa a
ser quem abre agentes: sem app ouvindo, o `mm` abre um Pi em segundo plano.

- `event: chat`, `{"company","account"}`: aviso para reler as conversas.
- `event: inbox_open`, `{id, company, account, target:"project:<id>", title, inbox_item, cwd, env{MEGAMIND_CONFIG, MEGAMIND_SPAWN_COMMAND}, expires_at}`:
  o app inicia `pi` com esse `env` (na pasta do projeto) e responde em até 2 min
  `POST /v1/inbox-open/{id}/result {"ok":true,"terminal_handle":"…"}` (ou `{"ok":false,"error_code":"…"}`) → `204`.

No `mm-space` (`inbox.js`): usa um space do projeto que já existe (o mostrado primeiro), senão cria um; abre uma aba
com o agente sem roubar o foco e mostra um aviso.

## Testar sem tocar no mm de verdade

`megamind/mods/mm-space/dev/e2e.py` sobe control, hub e `mm` temporários a partir do worktree do servidor e testa as
rotas acima com o código do próprio mod (`api.js`, `chat.js`, `events.js`, `inbox.js`, com `herdr` e `net` simulados): spaces, mensagens, `since`, conversas, pessoas, pedidos, aviso `chat` e `inbox_open` até o resultado chegar ao hub:

```sh
PYTHONPATH=~/Projects/megamind-wt/mm-chat-api/e2e/directory GOTOOLCHAIN=go1.26.3 \
  python3 -B megamind/mods/mm-space/dev/e2e.py   # rodar da raiz do megamind-app
```
