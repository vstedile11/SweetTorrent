Alta prioridade
3.1 Snapshot de 1 s carrega a biblioteca inteira — engine.rs:662-724, lib.rs:147-151

Cada tick clona o store completo, clona active, e monta um TorrentView por torrent com files: Vec<FileView>, trackers: Vec<TrackerView> e piece_map (engine.rs:311-316). Para 200 torrents com milhares de arquivos, isso é serialização + IPC + re-render de vários MB a cada segundo, mesmo sem nada mudar.

Não é bug de correção, é teto de escala. Um cliente real (qBittorrent com 500 torrents) vai engasgar aqui.

3.2 unwrap() em RwLock no Guardian — guardian.rs:131,137,143,156,174,190,258,266,278,297,327,340,444,452

Se qualquer thread der panic segurando um desses locks, todos os locks ficam envenenados e toda chamada seguinte do Guardian vira panic — inclusive o caminho que deveria proteger o usuário. Num componente de segurança, isso é o pior lugar para ter unwrap().

3.3 Sem CSP real — tauri.conf.json

"csp": null,
"dangerousDisableAssetCspModification": ["style-src", "script-src"]
O app carrega só assets locais, então o risco imediato é baixo — mas é a única camada que sobra se algo conseguir injetar HTML no webview principal. Custa pouco fechar.

Média prioridade
3.4 plugin_call aceita plugin_id do webview — plugins/commands.rs:56-69

O comentário diz "nunca de um argumento controlado pelo plugin", e isso é verdade para o plugin. Mas o webview principal (código confiável do app) pode chamar plugin_call("qualquer-id", "torrents.remove", ...) e as permissões conferidas serão as daquele plugin. Não é bypass — require() valida —, mas o modelo de confiança depende de "o webview principal nunca é comprometido". Vale registrar isso explicitamente no PLUGINS.md (se ainda não está) e, se quiser endurecer, amarrar plugin_id ao frame de origem real.

3.5 Magnet com prefixo em maiúsculas é rejeitado — sources.rs:42-57

strip_prefix("btih:") e strip_prefix("btmh:") são case-sensitive. magnet:?xt=urn:BTIH:... (comum em links colados de sites/agregadores) passa no is_magnet? Não — cai no false e o "abrir com" ignora silenciosamente. Validação de magnet também está duplicada em engine.rs (add_magnet), então corrigir exige tocar nos dois lugares.

3.6 added_at instável para torrents sem entrada no store — engine.rs:967

entry.map(...).unwrap_or_else(now_ms) faz um torrent sem StoreEntry receber now_ms() a cada snapshot. Como a lista ordena por added_at desc (engine.rs:714), esse torrent fica pulando para o topo eternamente. Fallback estável (0 ou handle.id()) resolve.

3.7 Reiniciar o motor para mudanças de configuração

Ligar/desligar o Guardian e várias opções de rede exigem restart completo (engine.rs:472, commands.rs:103-136). O código novo-derruba-o-velho é correto (se falhar, o antigo continua), mas o usuário vê todos os torrents caírem por alguns segundos. Aceitável hoje; vira atrito com muitos torrents.

Baixa prioridade
3.8 ratio = uploaded / bytes existentes, não uploaded/downloaded (engine.rs:918-922). Em torrents com dados pré-existentes (recheck), o número engana.
3.9 seeds.total/tcp/utp fixos em 0/None (engine.rs:948-960) — o motor não expõe, a UI mostra zeros que parecem dado real.
3.10 remove remove do store pela string crua (engine.rs:1558). Hoje a UI sempre manda o hex minúsculo, então funciona; um chamador com base32/maiúsculas deixa entrada fantasma no store.json.
3.11 sources.rs dedupe_key faz to_lowercase() no caminho inteiro (sources.rs:29-31) — no Linux, dois arquivos que só diferem por caixa colapsam no mesmo torrent.