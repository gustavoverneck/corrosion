# Novidades

O texto de cada versão aparece na página de releases e na janela de atualização do app.

## v0.21.0

- **Drive completamente refeito (mais orgânico e valvulado)** e revisão dos efeitos nativos:
  - **Drive**: agora usa oversampling 2× + ADAA, múltiplos estágios de ganho com acoplamento inter-estágio, bias dinâmico de catodo e sag de fonte (controle **Dinâmica**), além do novo modo **Amp** (valvulado dinâmico) e compensação automática de volume. Responde à força da palhetada sem o chiado digital/robótico.
  - **Caixa simples**: 4 modelos de gabinete (**4x12 Moderno**, **4x12 Vintage**, **2x12 Aberto**, **1x12 Combo**) e leve compressão de falante.
  - **Reverb**: modulação sutil nas linhas de atraso + passa-altas na entrada, eliminando a ressonância metálica em notas longas.
  - **Chorus e Delay**: interpolação cúbica (agudos preservados), passa-altas no efeito e saturação suave de fita nas repetições do Delay.
  - **Compressor**: joelho suave (soft-knee de 6 dB) para compressão mais musical.
- **Crossfade suave por pedal (5 ms)**: ligar/desligar qualquer pedal no footswitch sem cliques.
- **Reamostragem automática para amps NAM**: modelos de 48 kHz agora funcionam com timbre fiel mesmo em placas a 44,1 kHz ou 96 kHz.
- **Dual IR**: carregue uma 2ª resposta ao impulso no mesmo bloco de caixa e misture dois microfones com **Blend B** e **Fase B** (±2 ms).
- **Gravação alinhada em fase**: o sinal direto (DI) é alinhado aos 0,5 ms do limitador de gravação, e o limitador é zerado a cada nova tomada.
- **Cenas (Snapshots)** dentro do mesmo preset: salve até 4 cenas (Shift+clique ou botão **Salvar cena**) e troque instantaneamente (`Alt+1…4`) sem recarregar amps nem cortar o som.
- **Controle MIDI (MIDI Learn)** para pedais, cenas, looper, gravação, ritmo e tap tempo (em Configurações › Atalhos e no inspetor de cada pedal).
- **Player de faixa de acompanhamento (WAV/FLAC)**: botão **Faixa…** no Ritmo, com velocidade (50–150%), loop A–B e integração com o **Tom automático** da voz.
- **Contagem (1 compasso)** opcional antes de começar a gravar.
- **Mixer**: o botão Mudo do Corrosion agora silencia só o seu fone, sem cortar a transmissão.
- **Pacotes de preset** (Exportar/Importar pacote): salva o preset com os arquivos `.nam` e `.wav` (IR) embutidos num único arquivo.
- **Android**: alvos de toque maiores e painel inferior empilhado automaticamente em telas estreitas.

## v0.20.0

- **Corrigido o ruído por cima do som alto.** O limitador de proteção cortava o topo da onda de uma vez, e cada corte dava um estalinho: dezenas por segundo com o volume acima do teto. O novo limitador prevê o pico e abaixa o ganho em curva, sem estalo. Acrescenta só 0,5 ms de atraso, e nada se ele estiver desligado.
  - Vale também para a transmissão e para a gravação "só o instrumento", que cortava o som alto.
- Quando o som passa muito do teto, um aviso oferece **baixar o volume** na medida certa. Clicar no número do limitador faz o mesmo.

## v0.19.0

- **O Mixer agora é uma aba própria**, ao lado das abas de instrumento: só os programas e a transmissão, sem pedaleira, ritmo ou looper em volta. A aba fica vermelha enquanto a transmissão está no ar.
- Com o VB-CABLE novo, a primeira escolha é o **CABLE Input**, e não mais o "CABLE In 16ch". Se você já tinha uma saída escolhida, ela é mantida.

## v0.18.0

- **Mixer** (no lugar do botão Transmitir): todos os programas que tocam som no computador, com duas misturas separadas.
  - **Você ouve**: volume e mudo de cada programa no seu fone.
  - **Transmissão**: escolha quais programas vão para a chamada ou a live, cada um com o seu volume. Dá para ouvir o Discord e deixá-lo fora, ou calar a música só para você.
  - Programa novo começa fora da transmissão. A escolha fica salva.
  - A transmissão funciona também com o áudio do Corrosion desligado.
  - O controle por programa precisa do Windows 10 versão 2004 ou mais novo.
- **Entrada e saída na faixa de controle**: o nome do dispositivo aparece embaixo de cada medidor. Clique para trocar o dispositivo ou o canal sem abrir as Configurações.

## v0.17.0

- **Tom automático** na Afinação automática: o Corrosion descobre o tom da música pelas notas que você canta e, no Tocar junto, também pelos acordes da guitarra, do baixo ou do sax.
  - Enquanto dois tons ainda servirem, as notas dos dois são aceitas: na dúvida, a voz não é puxada para uma nota errada. Notas de fora da escala que o acompanhamento toca também valem.
  - Acompanha mudanças de tom. **Fixar este tom** trava o que foi achado, e **Ouvir de novo** recomeça ao trocar de música.
  - Já vem ligado nos modos do Estúdio, no Karaokê e na pedaleira inicial de voz. Nos seus presets, ligue no pedal.
- **Mostrar na pasta** abre a pasta certa no Windows, com a gravação selecionada. Antes, nomes com espaço levavam a Documentos.
- **A área central rola.** Com painéis abertos, a pedaleira e os controles do pedal continuam ao alcance pela roda do mouse ou pela barra.
  - Tocar junto, Estúdio, Chiado e Transmitir abrem um de cada vez. O afinador fica fixo no topo e ficou mais baixo.
  - Rolar a página por cima de um knob não muda mais o valor dele.
  - Escolher um pedal leva até os controles dele.
  - **Recolher painel**, no rodapé, deixa ritmo, looper e gravação numa linha só.
- Na janela pequena, o looper e a gravação não se sobrepõem mais, e a latência não fica cortada.

## v0.16.0

- **Estúdio** (botão na aba Voz): nove modos que montam a pedaleira de uma voz mixada em cada estilo. Pop, Rock, Rap, Trap, Sertanejo, MPB e acústico, Gospel e balada, R&B e soul, e Eletrônica.
  - **Ajustar microfone**: cante forte por 6 segundos e o ganho de entrada se acerta sozinho, no nível que os modos esperam.
  - O eco entra no tempo da música, pelo BPM do Ritmo.
  - Trocar de modo muda o caráter da voz, não o volume. O ganho do microfone e o volume de saída são mantidos, e **Voltar à minha pedaleira** desfaz a escolha.
- Dois pedais novos, em qualquer aba: **Saturação** (o calor de fita ou de válvula) e **Ambiência de estúdio** (eco e reverb em paralelo, que abaixam enquanto você canta e voltam no fim da frase).

## v0.15.0

- **Tocar junto** (botão ao lado das abas): mais de um instrumento ao mesmo tempo, cada um no seu dispositivo. Por exemplo, a guitarra na placa de som e a voz num microfone USB.
  - Cada instrumento tem a sua entrada, a sua pedaleira, o seu ganho, o seu volume e o seu mudo. A saída, a gravação, o looper e a transmissão recebem a soma.
  - Um ponto na aba mostra quem está tocando. Trocar entre essas abas só muda a pedaleira à vista: o som não para. O afinador segue a aba aberta.
  - O instrumento principal continua com a menor latência. Os extras têm um pouco mais de atraso, porque cada aparelho tem o seu relógio, e o Corrosion acerta a diferença sem cortes.
  - Se um aparelho for desconectado, só ele para.
  - Guitarra, baixo, voz e sax podem ser extras. A bateria toca junto quando é a principal.
- **Preset de karaokê** para a voz (menu do preset, na aba Voz): compressão firme, eco curto e reverb de sala grande, com a afinação automática pronta no pedal, desligada.
- Corrigido: abrir um preset de outro instrumento com o áudio ligado podia guardar vazia a pedaleira da aba anterior.

## v0.14.0

- **Transmitir** (botão no topo): manda o som do Corrosion também para uma segunda saída, sem mudar o que você ouve. Com um cabo virtual instalado (como o VB-CABLE, gratuito), o Discord, o Meet, o Zoom ou o OBS recebem o instrumento como se fosse um microfone.
  - O Corrosion reconhece o cabo virtual e já o deixa escolhido. Se não houver nenhum, mostra onde baixar.
  - **Microfone da fala**: escolha um microfone para a sua voz ir junto na chamada. Ele vai só para a transmissão; você não se ouve falando.
  - Volume próprio para a transmissão e para a fala, e a opção de mandar ou não o ritmo e o looper.
  - A transmissão corre à parte: se ela falhar, o som que você ouve não é afetado. Ela sempre começa desligada ao abrir o app.
  - Por enquanto, só no computador.

## v0.13.1

- **Menos estalos com placas que só trabalham em blocos de 10 ms** (adaptadores USB simples, saída de áudio pela placa de vídeo para monitor ou TV):
  - A margem automática agora também cresce quando a fila de saída chega a zerar, não só quando falta som de vez. Essas saídas puxam o áudio em blocos grandes e esvaziavam a fila a cada pouco, o que se ouvia como picotes.
  - Nesses aparelhos a entrada e a saída usam uma fila de 40 ms em vez da mínima. A latência não muda (o Corrosion continua lendo o som assim que ele chega), mas um atraso momentâneo do Windows não faz mais a placa perder pedaços do som.

## v0.13.0

- **Menos estalos e picotes no áudio**:
  - No modo WASAPI sincronizado, a correção da diferença de relógio entre entrada e saída não corta mais pedaços do som nem insere silêncio: o bloco é encolhido ou esticado aos poucos, o que não se ouve. Antes cada correção virava um estalo.
  - Se a saída chegar a ficar sem som (o Windows atrasou a thread de áudio), o Corrosion aumenta sozinho a margem um pouco, para a falha não se repetir. O quanto aumentou aparece no relatório de Diagnóstico.
  - Proteção contra "denormais": números minúsculos nas caudas de reverb, delay e amps NAM deixavam o processamento lento por instantes e causavam picotes. Agora são zerados (sem mudar o som).
  - A thread de áudio pede prioridade alta dentro da categoria de áudio profissional do Windows.
- **Remover chiado** (botão Chiado na barra de cima): com a guitarra ligada e as cordas abafadas, o Corrosion escuta o ruído por 2 segundos, acha os apitos finos e constantes (fonte do PC, placa de vídeo, monitor) e corta só esses tons, com filtros de poucos hertz de largura. As notas passam inteiras. Fica salvo entre as sessões.

## v0.12.0

- **Temas de cor**: escolha em Configurações › Geral › Tema. São quatro novos, todos pensados para o app inteiro (pedais, medidores, botões e janelas):
  - **Ferrugem** (o novo padrão): grafite quente com laranja de ferrugem e âmbar.
  - **Cobalto**: azul-noite com cobalto, frio e técnico.
  - **Grafite**: cinzas neutros, com a cor reservada para o que avisa.
  - **Óxido**: o primeiro tema claro, cor de osso com vermelho-óxido, para usar de dia.
  - O visual anterior continua disponível como **Azinhavre**.
- **Logo novo**: um C com a silhueta de uma palheta. Aparece no cabeçalho do app (na cor do tema), no ícone do programa, no instalador e no ícone do Android.

## v0.11.0

- **Corrosion para Android** (celular e tablet, Android 8 ou mais novo, 64 bits): baixe o `corrosion-android.apk` nesta página e abra no aparelho. Esta primeira versão traz a pedaleira completa (amps NAM, IRs e efeitos nativos), ritmo, metrônomo, looper, gravação em WAV e FLAC e a bateria tocada pela tela e pelo ritmo.
  - Entrada pelo microfone do aparelho, adaptador tipo iRig ou placa de som USB, com o áudio de baixa latência do Android (AAudio).
  - Para abrir amps e IRs baixados de outros apps, o Corrosion pede acesso aos arquivos; sem isso, copie-os para a pasta do app pelo cabo USB.
  - Ainda não tem no Android: plugins VST3, gravação em MP3, bateria eletrônica por USB-MIDI, vários microfones ao mesmo tempo e atualização dentro do app (baixe a versão nova por esta página).
- **Instalador para Windows** (`corrosion-windows-setup.exe`): instala sem pedir administrador, cria o atalho no Menu Iniciar e, se quiser, na área de trabalho, deixa escolher entre a versão padrão (WASAPI) e a com ASIO e aparece em "Aplicativos instalados" para desinstalar. A atualização dentro do app continua funcionando na versão instalada. Os `.exe` portáteis continuam disponíveis.
- O Corrosion ganhou ícone: no `.exe`, na janela e nos atalhos.
- Um aviso de falha momentânea do áudio (xrun) não desliga mais o som como se a placa tivesse sido desconectada.

## v0.10.0

- Nova aba **Bateria**, com dois modos:
  - **Bateria eletrônica / MIDI**: toque os kits do Corrosion com uma bateria eletrônica, um pad controller ou um teclado. Cada peça (bumbo, caixa, aro, palmas, chimbal fechado, no pedal e aberto, 3 tons, condução, cúpula e 2 pratos) tem som próprio (de qualquer kit ou um .wav seu), volume, afinação, pan e notas MIDI. O mapa já vem no padrão General MIDI das baterias Roland, Alesis e Yamaha, e o botão **Aprender nota** resolve o resto. O pedal do chimbal (CC4) abre e fecha o chimbal, e o aftertouch abafa os pratos.
  - **Bateria microfonada**: até 16 microfones, cada um numa entrada da placa, com ganho, gate, equalizador, compressor, pan, mudo e solo.
- Os efeitos da mixagem da bateria ficam na pedaleira da aba (compressor, equalizador e reverb).
- Gravação **multipista**: na bateria microfonada, o "sinal direto" grava um arquivo por microfone, numa pasta da tomada.
- O motor de áudio agora captura vários canais da placa ao mesmo tempo.

## v0.9.0

- O Corrosion avisa quando há versão nova e **pergunta** se você quer atualizar. Se aceitar, baixa, confere (tamanho e SHA-256) e troca o próprio programa; depois pergunta se pode reiniciar. Nada é instalado sem confirmação.
- Configurações > Sobre: ligar ou desligar a procura ao abrir, procurar agora e voltar a avisar sobre versões puladas.

## v0.8.0

- Gravação em WAV, FLAC ou MP3: tudo o que você ouve, só o instrumento ou o sinal direto (para reamp).
- Abas **Baixo** (amp de baixo, octaver, envelope filter) e **Voz** (afinação automática, de-esser).
- Configurações num lugar só, interface em português ou inglês e nova organização da tela.
- Pedais podem ser arrastados para mudar a ordem; remover um pedal pode ser desfeito.

## v0.7.0

- Bateria com amostras reais: kits Acústica, Vassourinha e Vintage, e a Eletrônica refeita.
