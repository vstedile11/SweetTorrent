# Plugins do SweetTorrent

Um plugin é uma **pasta fora do código do app**. Ele tem um manifesto
(`plugin.json`) e uma interface própria em HTML/JS. O app descobre a pasta,
valida o manifesto, liga/desliga o plugin e expõe uma API pequena — cada
método exige uma permissão declarada no manifesto.

```
plugins/
└── report/                    ← o id do plugin (mesmo do plugin.json)
    ├── plugin.json
    └── ui/
        ├── index.html         ← entrada (ou o caminho de `ui` no manifesto)
        ├── style.css          ← opcional: vira <style> na hora de carregar
        └── main.js            ← opcional: vira <script> na hora de carregar
```

Na hora de abrir, o host **inlina** os arquivos locais referenciados:
`<link rel="stylesheet" href="style.css">` vira `<style>`, `<script
src="main.js">` vira `<script>` e `<img src="logo.png">` vira um `data:` URI.
Aspas duplas, simples ou sem aspas funcionam igual. Endereços `http(s)://`,
`data:` e `//` ficam como estão (e não carregam: o plugin não tem rede).

## Onde ficam as pastas

| Situação | Pasta |
| --- | --- |
| Build de desenvolvimento (`npm run tauri dev`) | `<repositório>/plugins` |
| App instalado | `%APPDATA%\com.sweettorrent.app\plugins` |
| Variável `SWEETTORRENT_PLUGINS_DIR` | a que você apontar (vence as duas acima) |

O botão **Abrir pasta** na página *Plugins* mostra a pasta em uso.

## `plugin.json`

```json
{
  "id": "report",
  "name": "Library Report",
  "version": "0.2.0",
  "description": "Resume a biblioteca em números.",
  "author": "SweetTorrent",
  "ui": "ui/index.html",
  "permissions": ["torrents:read", "storage", "ui:contribute"]
}
```

| Campo | Obrigatório | O que faz |
| --- | --- | --- |
| `id` | sim | minúsculas, números, `.`, `-`, `_`; até 64 caracteres |
| `name` | sim | nome mostrado na interface |
| `version` | não | aparece ao lado do nome |
| `description` | não | texto da lista de plugins |
| `author` | não | crédito |
| `ui` | não | página de entrada (padrão `ui/index.html`), relativa à pasta |
| `permissions` | não | lista de permissões; sem elas o plugin não faz nada além de `log` |

Manifesto inválido não derruba nada: o plugin aparece na lista com o erro e
não pode ser ligado.

## Permissões

| Permissão | Libera |
| --- | --- |
| `torrents:read` | `torrents.list`, `torrents.get` |
| `torrents:control` | `torrents.pause`, `torrents.resume`, `torrents.remove` |
| `torrents:add` | `torrents.add` |
| `storage` | `storage.get/set/remove/list` (um JSON por plugin) |
| `notifications` | `notify` (aviso dentro do app) |
| `ui:contribute` | `menu.set` (menu de contexto) e `ui.set` (botões na barra da lista e da busca) |
| `network:guard` | `guardian.*` (interface e configuração do IP Guardian) |

Permissão desconhecida no manifesto = plugin inválido. `log` é sempre
permitido.

## API (`window.sweet`)

Toda função devolve uma `Promise`; erro do host vira `Promise` rejeitada com
a mensagem em português.

### App e torrents

```js
await sweet.app.info();            // { version, engineReady, pluginId }
await sweet.torrents.list();       // Torrent[] resumido (sem arquivos/trackers/mapa de peças)
await sweet.torrents.get('hash');  // Torrent completo (inclui os detalhes)
await sweet.torrents.pause('hash');
await sweet.torrents.resume('hash');
await sweet.torrents.remove('hash', false); // true = apagar arquivos
await sweet.torrents.add('magnet:?xt=...');  // ou caminho de .torrent
```

`sweet.app.info().version` é a versão do app (a mesma do `src-tauri/Cargo.toml`).

Cada `Torrent` traz `infoHash`, `name`, `size`, `progress`, `status`
(`downloading`/`seeding`/`paused`/`queued`/`checking`/`error`),
`downloadRate`, `uploadRate`, `downloaded`, `uploaded`, `ratio`, `seeds`,
`peers`, `savePath`, `tags`, etc. — os mesmos números que a lista mostra.

`torrents.list()` é o resumo que a lista também usa: não inclui `files`,
`trackers` nem `pieceMap`, porque carregar isso para a biblioteca inteira é
caro em torrents grandes. Para os detalhes de um torrent específico, use
`torrents.get(hash)`, que devolve esses três campos junto.

### Idioma

```js
sweet.locale;                                  // 'en' | 'pt-BR' — idioma da interface do app
sweet.onLocale(function (lang) { render(); }); // dispara quando o usuário troca, sem recarregar
```

Todo texto do plugin — painel, rótulos de `menu.set`/`ui.set` — deve seguir
`sweet.locale` (tabela de strings por idioma; o padrão completo está no README
do repositório da loja). O app reenvia o idioma quando um plugin é ligado ou
recarregado, então `sweet.locale` nunca fica para trás.

### Tema

```js
sweet.theme;                                  // 'dark' | 'light' — tema da interface do app
sweet.onTheme(function (theme) { render(); }); // dispara quando o usuário troca, sem recarregar
```

Além do valor em `sweet.theme`, o host escreve `data-theme="dark|light"` no
`<html>` do documento do plugin **antes do primeiro frame** e mantém o atributo
atualizado. Isso basta para um plugin se adaptar sem nenhuma linha de JS:

```css
:root { --painel: #12151b; --texto: #e7eaee; color-scheme: dark; }
:root[data-theme='light'] { --painel: #ffffff; --texto: #16191f; color-scheme: light; }
```

O host também injeta um `<style id="__sweet-theme">` com as mesmas variáveis do
app (`--panel`, `--panel-2`, `--text`, `--muted`, `--accent`, `--green`,
`--red`, `--blue`, `--line`, `--well`, `--shadow`, `--radius`), já trocando com
`data-theme`. Um plugin que só usa `var(--panel)`/`var(--text)` no `body` fica
no tema certo de graça; quem define a própria paleta só precisa cobrir o seletor
`[data-theme='light']` (ele tem precedência sobre `:root` simples). O atributo é
gravado por script interno, então também não há flash do tema errado ao abrir.

### Armazenamento

```js
await sweet.storage.set('chave', { qualquer: 'json' });
const valor = await sweet.storage.get('chave');   // null se não existir
await sweet.storage.remove('chave');
await sweet.storage.list();                        // ['chave', ...]
```

Fica em `%APPDATA%\com.sweettorrent.app\plugin-data\<id>.json`.

### Interface

```js
// itens que aparecem no menu de contexto de um torrent
sweet.menu.set([
  { id: 'destacar', label: 'Destacar no relatório', openPanel: true },
]);

sweet.onAction(({ actionId, torrent }) => {
  // torrent = { infoHash, name, magnet, savePath }
});

sweet.notify('Título', 'Mensagem');   // aviso dentro do app
sweet.log('texto', 'info');           // 'info' | 'warn' | 'error'
```

`openPanel: true` abre o painel do plugin junto com a ação; sem isso a ação
chega em silêncio (bom para "copiar", "adicionar", etc.).

### Botões na interface do app

`ui:contribute` deixa o plugin adicionar botões a *slots* fixos do app. O
app controla *onde* o botão aparece e como ele se comporta; o **ícone vem do
próprio pacote do plugin** (o pacote fica autocontido). Clicar abre o painel
do plugin (num popover que desliza do botão):

```js
// slot 'list-toolbar': barra no topo da lista de torrents (canto direito)
// slot 'search-toolbar': ao lado da busca global (topo da janela)
sweet.ui.set([
  { slot: 'list-toolbar', id: 'report', icon: 'ui/icon.svg', label: 'Relatório da biblioteca' },
  { slot: 'search-toolbar', id: 'guard', icon: 'ui/guardian.svg', label: 'IP Guardian', state: 'active' },
]);
```

- `slot`: `list-toolbar` ou `search-toolbar`. Slots desconhecidos são ignorados.
- `icon` (recomendado): caminho de um asset de imagem **dentro do pacote do
  plugin** (ex.: `'ui/icon.svg'`), resolvido pelo host com as mesmas regras
  seguras do bundle (`safe_join`, sem sair da pasta). Formatos: `svg`, `png`,
  `jpg`, `gif`, `webp`, `ico`. Prefira SVG monocromático (o app tinge o ícone
  pela cor do botão). Se o asset for inválido/ausente, cai no ícone genérico.
  Para compatibilidade, nomes legados embutidos no app ainda são aceitos:
  `book`, `chart`, `clock`, `globe`, `power`, `shield`, `sparkles`, `star`, `tag`.
- `state`: `''` (apagado), `'active'` (brilho azul), `'alert'` (âmbar) ou `'danger'` (vermelho vivo) — chame `ui.set`
  de novo para mudar; o app reflete na hora.
- `text`: até 24 caracteres ao lado do ícone — o botão quadrado vira **retângulo**
  (ex.: `'Off'`, `'Strict'`, `'Alert'`); vazio = só o ícone.
- `panel` (opcional): geometria do popover que abre do botão — `{ w, h, align }`:
  `w` 280–560 px, `h` 240–760 px (0 = padrão do app), `align` `'start'` | `'center'`
  (padrão) | `'end'` — com `'end'` a borda direita do painel encosta no botão, e o
  **X fica logo abaixo do ícone** que o abriu. Valores fora dos limites são cortados
  pelo host, não rejeitados.
- `id`: chave do botão (≤ 64); `label`: tooltip (≤ 48). Máx. 8 botões por plugin.

O botão abre o mesmo painel de `sweet` (o iframe do plugin), então use
`sweet.onAction` ou estado próprio para decidir o que mostrar.

### IP Guardian (`network:guard`)

O IP Guardian **não tem interface nativa**: quem mostra e configura tudo é o
plugin `ip-guardian` (escudo na barra de busca, popover com interface, modo e
regras). O app guarda apenas o *mecanismo* — amarrar o motor ao IP do túnel e o
kill-switch — em Rust, com estado em `guardian.json`.

```js
const cfg = await sweet.guardian.get();          // { enabled, device, mode, disableUpnp, ... }
const st  = await sweet.guardian.status();       // { up, ip, pausedCount, events, config }
const ifs = await sweet.guardian.interfaces();   // [{ name, ip, kind }]
await sweet.guardian.set({ config: { ...cfg, enabled: true, device: 'WARP', mode: 'strict' } });
```

O enforcement não depende do iframe: ele roda no host desde o boot. Se o plugin
*ativou* a guarda (`activatedBy`) e for **desativado** pela tela de plugins, o
app libera a guarda sozinho. Se a pasta do plugin sumir sem desativação, o estado
persistido continua valendo — desinstalar um plugin não pode vazar o IP.

Um plugin com `network:guard` controla o kill-switch. Instale só plugins em que
você confia: desligar a guarda com o túnel fora do ar retoma o tráfego pela rota
padrão.

## Modelo de segurança

- A interface do plugin roda num `iframe sandbox="allow-scripts"`, com
  **origem opaca**: não alcança o DOM do app, não tem IPC do Tauri e não lê
  `localStorage` do app.
- CSP `default-src 'none'` dentro do iframe: sem `fetch`, sem XHR, sem
  imagens externas. Quem quiser rede vai precisar de uma permissão de rede —
  ainda não existe.
- O host identifica o plugin pelo **`event.source` da mensagem**, nunca por um
  campo enviado pelo plugin. Um plugin não consegue chamar em nome de outro.
- Tudo que o plugin pede passa por `plugin_call`, que confere permissão e
  estado (ligado/desligado) antes de tocar no motor.

Nada roda sem o usuário ligar o plugin, e desligar tira o iframe, o menu e o
acesso ao motor.

## Loja de plugins

Os plugins publicados ficam em
`https://github.com/vstedile11/SweetTorrent-plugins`. A página *Plugins* junta o
que está no disco com o catálogo: **um card por plugin**, sem duplicar. Acima do
primeiro card, os filtros **Todos** e **Instalados**.

Ao lado do nome fica o botão de estado, sempre do mesmo tamanho:

- **Instalado** (verde) — na versão do catálogo;
- **Disponível** (cinza) — está na loja mas não no disco; clicar baixa e instala
  (entra desligado, como qualquer plugin novo);
- **Atualizar** (amarelo) — o catálogo tem versão maior; clicar baixa a nova,
  troca a pasta e recarrega o iframe sem fechar o app;
- **Atualizando** (amarelo, com spinner) — download/instalação em andamento.

Ao lado do estado, a lixeira vermelha apaga a pasta do plugin (e o storage
dele). Se o plugin tinha ativado o IP Guardian, a guarda é liberada para não
sobrar uma trava sem interface para desligar. A lixeira fica desabilitada em
plugin que só está no catálogo.

O catálogo é o `index.json` do repositório, gerado por
`scripts/build-index.mjs` a partir de `plugins/*/plugin.json`. Publicar um
plugin novo é só criar a pasta, gerar o índice e dar push na `main`. Sem
internet, a página avisa que o catálogo não carregou e continua mostrando os
plugins instalados.

O host baixa apenas os arquivos do plugin escolhido, valida o manifesto e o
`id`, recusa caminhos que escapam da pasta, limita o tamanho e só troca a versão
antiga depois que tudo chegou — se a atualização falhar no meio, o plugin
instalado continua intacto.

Em build de desenvolvimento a pasta lida é a do projeto (`plugins/`), então
instalar pela loja grava ali: é o mesmo lugar que o `npm run tauri dev` enxerga.
Para apontar para outra pasta sem recompilar, use `SWEETTORRENT_PLUGINS_DIR`.
Os arquivos baixados ficam em `.staging-*`/`.old-*` durante a troca e essas
pastas são ignoradas na leitura.

## Ciclo de desenvolvimento

1. Crie a pasta em `plugins/<id>/` com o manifesto e `ui/index.html`.
2. `npm run tauri dev` — o app lê essa pasta automaticamente.
3. Na página *Plugins*, ligue o plugin; o botão que ele contribui abre o painel.
4. Alterou HTML/CSS/JS? **Recarregar** (na página de plugins) relê do disco e
   recria o iframe.

Limitações conhecidas desta base:

- o plugin não pode escrever arquivos, abrir janelas, nem usar a rede;
- não há canal de eventos contínuo do host para o plugin — o padrão é o
  plugin consultar (`setInterval` + `sweet.torrents.list()`);
- o iframe fica montado com o painel fechado (mantém estado), mas o navegador
  pode estrangular `setInterval` de iframe escondido depois de alguns minutos.

## Exemplos

O repositório traz dois plugins prontos, para copiar como molde:

| Pasta | O que faz | Permissões |
| --- | --- | --- |
| `plugins/report/` | lê a biblioteca, mostra números reais, guarda o último destaque no storage e registra um item de menu de contexto | `torrents:read`, `storage`, `notifications`, `ui:contribute` |
| `plugins/ip-guardian/` | interface completa do IP Guardian: escudo na barra de busca, popover com adaptadores, modo e regras | `network:guard`, `torrents:read`, `storage`, `ui:contribute` |

Comece pelo `report`: ele cobre a API de leitura, o storage, as contribuições de
interface e o painel num só lugar.