----CORREÇÕES-----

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


-----MELHORIAS-----

## Tier 1 — o que um usuário sente falta na primeira semana

*Feito em 1.1.0: itens 1 a 5 (multi-seleção, regras de semeadura, mover dados + exportar .torrent, notificação/ação ao concluir e bandeja completa).*

[X] - 1. **Multi-seleção e ações em lote.** Hoje a lista é single-select (`selectedId`). Ctrl/Shift + barra contextual (pausar, retomar, remover, etiquetar, verificar) é o que mais dói quando a biblioteca passa de ~30 torrents. É também pré-requisito para quase todo o resto.
[X] - 2. **Regras de semeadura.** Não existe meta de ratio nem limite de tempo — só limite global de velocidade. O básico: "parar ao atingir ratio X", "parar após Y horas semeando", com opção global e override por torrent. Isso é o que transforma o app em cliente de uso contínuo (senão você semeia para sempre ou para na mão).
[X] - 3. **Mover dados + exportar `.torrent`.** Não há comando para mudar a pasta de destino de um torrent já adicionado, nem para salvar o `.torrent` de volta no disco. São duas operações triviais no qBittorrent e ausentes aqui hoje.
[X] - 4. **Notificação de conclusão + ação ao concluir.** Não há nenhuma notificação de sistema (o plugin do Guardian tem canal, mas o app não notifica download pronto). Junto vem o clássico: ao concluir, abrir a pasta / dormir / desligar / fechar o app.
[X] - 5. **Bandeja à altura.** O menu tem só "Abrir" e "Sair", com strings **hardcoded em PT** — destoa de todo o resto i18n-first. Um menu com "Pausar tudo / Retomar tudo", velocidade atual e limites resolveria a operação em segundo plano.

## Tier 2 — potência e conforto

6. **Agendador / limites alternativos** ("modo tartaruga" por faixa de horário e dia da semana).
7. **Pasta monitorada** (auto-adiciona `.torrent`/magnet que aparecer nela) — barato e muito útil.
8. **Estatísticas vitalícias** e gráfico persistente; hoje o gráfico e os totais são da sessão.
9. **Atalhos globais** (Ctrl+F busca, Espaço pausa, Del remove, Ctrl+N adicionar) — há só handlers locais de modal.
10. **Backup/restauração de configurações** e **importar lista do qBittorrent/Transmission** (export JSON/`magnet:` em lote). Migração é o maior atrito para trocar de cliente.
11. **Teste de porta/NAT + diagnóstico** ("sua porta está acessível? DHT quantos nós?") — ajuda a explicar velocidade baixa sem abrir issue.

## Tier 3 — diferencial

12. **Criar `.torrent`** (pasta/arquivo, trackers, tamanho de peça).
13. **RSS com filtros** de auto-download.
14. **Busca integrada** — e aqui o encaixe é elegante: provedores de busca como *plugins* no mesmo sandbox que você já construiu.
15. **Web UI / acesso remoto** (grande, mas é o que falta para "completo" de verdade).

## Ajustes de manutenção que valem junto

- **i18n residual**: a descrição da associação de arquivo no `tauri.conf.json` (`"Arquivo de torrent"`) é o último texto fixo em PT.
- **Log viewer / "abrir pasta de logs"** nas configurações — hoje erro do motor some no console.
- **Limite de velocidade por torrent**: o librqbit não expõe rate limit por torrent; daria para fazer throttle no app, mas é caro e arriscado. Eu deixaria explicitamente fora do curto prazo e manteria só global + prioridade de fila.
- **Snapshot de 1 s** com a janela escondida na bandeja: vale um intervalo adaptativo para não gastar CPU à toa.