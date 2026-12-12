## SweetTorrent v1.2.0

Primeira versão com **SweetTorrent Link** e com o motor afinado. Atualize pelo
botão **ATUALIZAR** no topo do app, ou baixe o instalador abaixo.

### Novidades

- **SweetTorrent Link** — uma página web servida pelo próprio app para ver e
  controlar os torrents do navegador ou do celular na mesma rede. Vem
  **desligada** e só escuta em `127.0.0.1` até você liberar o acesso pela rede
  local. Pede uma senha numérica de 4–6 dígitos, com bloqueio progressivo em
  tentativas erradas e sessões que expiram em 7 dias. HTTPS opcional com
  certificado local.
- **Tema claro / escuro / sistema**, seguindo o Windows na opção "sistema"
  (inclusive a cor do fundo antes do primeiro frame, sem flash branco).
- **Arrastar-e-soltar** arquivos ou magnet links na janela, com pré-visualização
  e escolha de arquivos antes de baixar.

### Motor

- **Escolha de peça rarity-first** nas primeiras conexões de cada torrent: em
  vez de todos os peers disputarem a peça "da moda", as conexões iniciais vão
  atrás do que menos peers têm. A passada de raridade é limitada às primeiras 16
  conexões, para não repetir o custo a cada peer num enxame grande.
- **O store em memória não desaparece mais durante a gravação.** Antes o
  `persist` tirava o store da memória antes de salvar; nessa janela, pausar um
  torrent ou mudar tags criava uma entrada nova, e a próxima gravação salvava
  esse store pela metade por cima do disco.
- **Limite de tempo de semeadura** conta o minuto em andamento, não só os
  minutos já gravados (antes podia atrasar até 59 s).

### Correções

- **Sair pela bandeja agora grava o store.** Fechar a janela só esconde o app,
  então "Sair" pela bandeja é a saída normal — e era exatamente ali que pausa,
  tags e regras de semeadura feitas desde a última gravação se perdiam.
- **O botão ATUALIZAR instala a versão que ele mostrou.** Antes o clique refazia
  a consulta de atualização; se a rede falhasse, o clique não fazia nada.
- **uTP e IPv6 ligados por padrão** (`settings.json` migra sozinho, versão 6).
  Se sua rede se comportar melhor sem, é uma opção nas configurações.

### Notas

- Requer Windows 10/11 com WebView2.
- Quem está na v1.1.0 não precisa fazer nada: settings antigos são migrados na
  primeira abertura.
- Os dois instaladores (NSIS e MSI) são assinados; o app confere a assinatura
  antes de instalar a atualização.
