# Corrosion

![Interface do Corrosion](docs/interface.png)

Pedaleira, amplificador e pequeno estúdio em tempo real, escrito em Rust: você liga a **guitarra**, o **baixo**, o **microfone**, o **sax** ou a **bateria** (eletrônica por MIDI ou acústica com vários microfones) na placa de som e toca pelo PC, com **amps NAM**, **caixas por IR**, **plugins VST3** e efeitos nativos, tudo com foco em **baixa latência**. Dá para **gravar** direto no app, em WAV, FLAC ou MP3.

## Download

### Windows

O jeito mais simples é o **instalador**, `corrosion-windows-setup.exe`, na página [Releases](../../releases): ele instala só para o seu usuário (sem pedir administrador), cria o atalho no Menu Iniciar, deixa escolher a versão com ASIO e aparece em "Aplicativos instalados" para desinstalar. As configurações e os presets ficam se você desinstalar.

Se preferir não instalar nada, baixe o `.exe` portátil:

- **`corrosion-windows-wasapi.exe`**: a recomendada. Funciona em qualquer PC e já tem latência baixa sem ASIO (veja abaixo).
- **`corrosion-windows-asio.exe`**: igual, mais o suporte a drivers ASIO, para quem prefere usá-los.

É só executar, não precisa instalar. O Windows pode mostrar o aviso do SmartScreen porque o executável não é assinado: clique em "Mais informações" → "Executar assim mesmo".

### Android (celular e tablet)

Baixe o **`corrosion-android.apk`** na mesma página, no próprio aparelho, e abra o arquivo. O Android pede para permitir a instalação de apps desta fonte (o navegador ou o gerenciador de arquivos): permita e confirme. Precisa de Android 8 ou mais novo, 64 bits.

- **Entrada**: microfone do aparelho, adaptador tipo iRig (no conector de fone ou USB-C) ou placa de som USB (pelo cabo OTG). Escolha em Configurações > Áudio.
- **Use fone de ouvido** com o microfone do aparelho: no alto-falante, o som volta para o microfone e microfona.
- **Arquivos**: o app tem um navegador de arquivos próprio. Para abrir amps NAM e IRs baixados pelo navegador (pasta Download), libere o acesso a todos os arquivos quando ele pedir. As gravações vão para Música/Corrosion e os presets para Documentos/Corrosion/Presets.
- Ainda não tem no Android: plugins VST3, gravação em MP3, bateria eletrônica por USB-MIDI, vários microfones ao mesmo tempo e atualização dentro do app (as versões novas saem na página de releases).

## Formatos que ele lê

| Formato | Para quê | Por que este |
|---|---|---|
| **`.nam`** (Neural Amp Modeler) | amps, pedais, amp+caixa | Formato aberto e gratuito que virou o padrão de captura de amps. Milhares de capturas grátis no [TONE3000](https://www.tone3000.com). Lê WaveNet (A1), LSTM e o novo **A2**. |
| **`.wav`** (IR) | caixa/gabinete, microfonação | Padrão universal de IR de caixa. Mono ou estéreo, 16/24/32 bits ou float, qualquer taxa (é reamostrada na carga). |
| **`.vst3`** | qualquer efeito de terceiros | O formato de plugin mais usado no Windows e no Linux. Funciona com reverbs, delays, compressores e até sims de amp comerciais. |

Também tem **metrônomo**, **bateria** com 13 ritmos prontos e 4 kits (três deles gravados de baterias reais), um editor para **criar o seu próprio ritmo**, um **looper** com camadas e um **gravador**.

Efeitos nativos (sem arquivo): **Afinação (pitch shifter)** para tocar em Eb, D, C… sem mexer nas tarraxas, Noise Gate, Compressor, Drive (overdrive/distorção/fuzz com anti-aliasing ADAA), Equalizador paramétrico, Caixa simples (filtros), Chorus, Delay (com ping-pong), Reverb (sala, hall, plate), **Amp de baixo**, **Octaver**, **Envelope filter**, **Afinação automática** (autotune), **De-esser**, Pré de microfone, Harmonia, Dobrador e Rádio/Lo-fi.

Extras: afinador cromático (com as cordas soltas de guitarra e baixo e Lá de referência ajustável), medidores de entrada/saída, medidor de carga do DSP, limitador de proteção na saída, presets em JSON, interface em **português ou inglês**.

## Como compilar

Precisa do Rust (https://rustup.rs). Use **sempre `--release`** para tocar.

### Windows (recomendado: ASIO)

```bat
cargo build --release
target\release\corrosion.exe
```

Isso usa o WASAPI, que funciona em qualquer PC mas tem latência maior. Para latência baixa, compile com **ASIO**:

1. Instale o LLVM (https://releases.llvm.org) e defina `setx LIBCLANG_PATH "C:\Program Files\LLVM\bin"`.
2. Tenha o Visual Studio (Build Tools com C++) instalado.
3. `cargo build --release --features asio` (o SDK ASIO é baixado automaticamente).
4. Na interface, escolha o driver **ASIO** e o driver da sua placa. Sem driver ASIO próprio, use o ASIO4ALL ou o FlexASIO.

### Linux

```bash
sudo apt install libasound2-dev pkg-config     # Debian/Ubuntu
cargo build --release                           # ALSA
cargo build --release --features jack           # JACK / PipeWire-JACK (recomendado)
./target/release/corrosion
```

Com PipeWire, rode com `pw-jack ./target/release/corrosion` e escolha o driver JACK.

### Android

Precisa do SDK e do NDK do Android e do [cargo-ndk](https://github.com/bbqsrc/cargo-ndk). Não usa Gradle: o script monta o APK com as ferramentas do SDK.

```bash
rustup target add aarch64-linux-android
cargo install cargo-ndk
cargo ndk -t arm64-v8a -P 26 rustc --lib --release --crate-type cdylib
ANDROID_HOME=~/Android/Sdk ANDROID_NDK_HOME=~/Android/Sdk/ndk/<versão> android/build-apk.sh
adb install dist/corrosion-android.apk
```

Sem `KEYSTORE`/`KEYSTORE_PASSWORD`, o APK é assinado com uma chave de teste descartável. Os erros do app aparecem em `adb logcat -s Corrosion`.

## Como usar

1. Abra **Configurações** (canto superior direito, ou Ctrl+,) e vá em **Áudio**: escolha driver, entrada, o **canal onde o instrumento está ligado**, saída, taxa (**48000 Hz**, a taxa da maioria dos `.nam`) e buffer (comece com 128; desça para 64 ou 32 se o PC aguentar). Clique em **Aplicar**. A placa fica salva para as próximas vezes.
2. Escolha a aba do instrumento (**Guitarra**, **Baixo**, **Voz**, **Sax** ou **Bateria**) e clique em **Ligar**.
3. A cadeia aparece como uma **pedaleira**: o sinal vai da Entrada, à esquerda, até a Saída, à direita. Use **Adicionar** para colocar um efeito: os sugeridos para o instrumento aparecem primeiro, e também dá para carregar um amp NAM, uma caixa por IR ou um plugin VST3.
4. Gire os knobs arrastando para cima ou para baixo, ou com a roda do mouse. **Shift** dá ajuste fino e **duplo clique** volta ao valor padrão. O footswitch liga e desliga o pedal. **Arraste um pedal** para mudar a ordem.
5. Clique num pedal para abrir todos os controles dele embaixo da pedaleira, com dicas e leituras ao vivo (redução de ganho do compressor, nota corrigida pelo autotune).
6. **Som direto** (ou a tecla B) desliga todos os pedais de uma vez para ouvir o instrumento sem efeitos; ritmo e looper continuam. O afinador sempre usa o som direto.
7. Ajuste o **Ganho** (na faixa de cima) para o medidor de entrada chegar perto do amarelo nas notas fortes. O **Volume** vai até +36 dB; o limitador de proteção segura picos acima de −1 dBFS.
8. O nome do preset fica no topo, com um ponto quando há mudanças não salvas. Clique nele para **Salvar** (Ctrl+S), **Abrir** (Ctrl+O), ver os **recentes** ou voltar à pedaleira inicial. Caminhos relativos no preset valem a partir da pasta do próprio preset.

Uma cadeia típica de guitarra: Gate → (Drive) → Amp NAM → Caixa IR → Delay → Reverb. Se o seu `.nam` já inclui a caixa (captura "full rig"), não use IR.

### Abas de instrumento

Cada instrumento tem a sua pedaleira, o seu canal de entrada e o seu ganho. Ao trocar de aba com o áudio ligado, os pedais são trocados sem parar o som (e sem interromper uma gravação). O ritmo e o looper são os mesmos em todas. Ao fechar o app, as quatro pedaleiras ficam guardadas e voltam como estavam.

**Baixo.** A pedaleira inicial é Noise Gate → Compressor → **Octaver** → **Envelope filter** → **Amp de baixo** → Chorus (octaver, envelope e chorus desligados, prontos para o footswitch).

- **Amp de baixo**: o sinal é dividido em 250 Hz e só os médios e agudos passam pela saturação; o grave fica sempre limpo e firme, como nos pedais de pré de baixo. **Blend** mistura o saturado com o limpo. Equalizador de 3 bandas com médio ajustável e caixas **4x10**, **8x10**, **1x15** ou **Linha (DI)** para mandar direto para a mesa.
- **Octaver**: uma e duas oitavas abaixo, no estilo dos octavers analógicos (divisão de frequência), com controle de timbre do sub.
- **Envelope filter**: o filtro abre conforme a força da dedada ou palhetada, o "quack" do funk. Passa-baixas ou passa-banda, subindo ou descendo.
- O afinador mostra as cordas soltas **B E A D G**, e o pedal de afinação mostra as notas do baixo (E A D G → D G C F…).

**Voz.** A pedaleira inicial é Pré de microfone → Noise Gate → **Afinação automática** → **De-esser** → Compressor → Dobrador → Delay → Reverb Plate.

- **Afinação automática**: detecta a nota cantada e leva para a nota certa da escala. Escolha o tom e a escala (cromática, maior, menor, pentatônicas, blues). **Velocidade** baixa (1 a 10 ms) dá o efeito robótico famoso; de 30 a 80 ms a correção fica natural. **Força** controla quanto corrigir. O editor do pedal mostra a nota cantada e para onde está indo.
- **De-esser**: abaixa só o chiado do "s" e do "ch", com a opção **Ouvir só o chiado** para achar a frequência.
- **Harmonia no tom**, **Dobrador**, **Rádio/Telefone/Megafone** e o Delay com ping-pong também ficam à mão.

**Sax.** Funciona como um processador vocal de pedal, pensado para o sax captado por microfone: **Pré de microfone** → Noise Gate → Compressor → **Harmonia no tom** → **Dobrador** → Chorus → Delay → Reverb **Hall**.

- **Pré de microfone**: corte de graves (tira ronco e barulho das chaves), corpo e presença.
- **Harmonia no tom**: escolha o tom e a escala (maior ou menor) da música; o efeito detecta a nota que você toca e escolhe o intervalo dentro da escala, como os pedais de harmonia vocal. Em Dó maior, a "3ª acima" de um Mi é Sol (3ª menor) e a de um Fá é Lá (3ª maior). Até duas vozes, uma de cada lado do estéreo. Para sax, a opção **Tom escrito para** deixa escolher o tom como está na partitura (sax em Sib ou Mib). Funciona com uma nota por vez.
- **Harmonia (intervalo fixo)**: o mesmo, mas com intervalos que não mudam (bom para oitavas e quintas paralelas).
- **Dobrador**: duas cópias levemente atrasadas e desafinadas, que soam como dois saxofones tocando juntos.
- O afinador do sax mostra a nota de concerto ou a escrita para sax em Si♭ (soprano, tenor) ou Mi♭ (alto, barítono).

Todos os efeitos aparecem em todas as abas (em **Outros efeitos**, quando não são os sugeridos).

#### Estúdio: modos de voz por estilo

O botão **Estúdio**, na aba Voz, monta a pedaleira de uma voz mixada em cada estilo.

1. Com o áudio ligado, clique em **Ajustar microfone** e cante a parte mais forte da música por 6 segundos. Os compressores dependem desse nível.
2. Escolha o modo. O ganho do microfone e o volume de saída não mudam.
3. Marque o BPM da música no **Tap** do Ritmo e clique em **Acertar o eco**, se o botão aparecer.

| Modo | Caráter |
|---|---|
| Pop | Brilhante, bem nivelada, dobra larga e eco de colcheia |
| Rock | Médios à frente, saturação de válvula, eco curto e pouca sala |
| Rap | Seca e cheia, quase sem ambiência |
| Trap | Afinação automática forte, brilho e eco de um lado para o outro |
| Sertanejo | Quente e clara, reverb Hall e eco de semínima |
| MPB e acústico | Um compressor só e leve: a dinâmica da voz fica |
| Gospel e balada | Hall grande e eco longo, que abrem no fim da frase |
| R&B e soul | Macia, com ar nos agudos, dobra discreta e plate |
| Eletrônica | A mais nivelada e larga, eco pontuado e afinação automática |

A cadeia segue a ordem de um estúdio: limpeza, afinação, compressor rápido para os picos, compressor lento para a frase, equalizador, de-esser, saturação, dobra e ambiência em paralelo. Trap e Eletrônica já vêm com a **Afinação automática** ligada. São pontos de partida: ajuste nos pedais e salve como seu.

#### Tom automático

Com **Tom automático** ligado no pedal **Afinação automática**, o Corrosion descobre o tom pelas notas que você canta e, no **Tocar junto**, também pelo instrumento que acompanha (guitarra, baixo ou sax). Com acordes, bastam uns 5 segundos; só com a voz, umas 10 a 15 notas.

Tom maior e relativo menor aparecem juntos (Sol maior / Mi menor), porque têm as mesmas notas. Enquanto houver dúvida entre tons, as notas de todos os possíveis são aceitas. **Fixar este tom** trava o resultado; **Ouvir de novo** recomeça ao trocar de música. O detector só ouve o que entra no Corrosion: uma música tocando em outro programa não conta.

Para cantar por cima de uma música, abra o menu do preset na aba Voz e escolha **Preset pronto: Karaokê**: compressão firme, eco curto e reverb Hall. Se quiser correção de afinação, ligue o footswitch da **Afinação automática**.

### Tocar junto: vários instrumentos ao mesmo tempo

O botão **Tocar junto**, ao lado das abas, liga outros instrumentos além do principal, cada um no seu dispositivo (ou em outro canal da mesma placa).

1. Abra a aba do instrumento que precisa da menor latência. Ele é o **principal** e usa a entrada de Configurações > Áudio.
2. Clique em **Tocar junto**, ligue o outro instrumento e escolha o dispositivo e o canal dele.
3. Ajuste o volume de cada extra no mesmo painel. **Pedais** abre a pedaleira dele.

Um ponto na aba mostra quem está tocando. Clicar numa aba com ponto só muda a pedaleira à vista; clicar numa sem ponto troca o instrumento principal, e os extras continuam. A saída, a gravação ("tudo" e "só o instrumento"), o looper e a transmissão recebem a soma; o "sinal direto" grava só o principal.

Os extras têm um pouco mais de atraso que o principal, porque entram pelo modo compartilhado do sistema. A bateria só toca junto quando é a principal. Com microfone, use fones: com caixas de som ele capta a saída e pode apitar.

### Bateria

A aba **Bateria** tem dois modos, escolhidos no topo da aba.

**Bateria eletrônica / MIDI.** Ligue a bateria eletrônica, um pad controller ou um teclado por USB (ou interface MIDI) e escolha o aparelho em **Entrada MIDI**. A tela mostra 14 pads, um por peça: bumbo, caixa, aro, palmas, chimbal fechado, chimbal no pedal, chimbal aberto, tom 1, tom 2, surdo, condução, cúpula, prato 1 e prato 2. Os pads piscam quando a peça toca e também tocam com um clique (Shift + clique toca fraco), útil para testar sem a bateria.

Clique num pad para editar a peça:

- **Som**: qualquer instrumento de qualquer kit do Corrosion (Acústica, Vassourinha, Vintage, Eletrônica), um **.wav seu** ou nenhum. Dá para misturar, por exemplo bumbo do Vintage com caixa da Acústica.
- **Volume**, **afinação** (em semitons, com décimos) e **pan**.
- **Notas MIDI**: o mapa já vem no padrão General MIDI, usado pelas baterias Roland, Alesis e Yamaha, inclusive aros e bordas. Para mudar, clique em **Aprender nota** e bata no pad, ou escolha a nota na lista.

Opções do kit inteiro: trocar o kit de todas as peças de uma vez, restaurar o mapa General MIDI, **resposta à força** (leve, normal ou firme) e **pedal do chimbal invertido** para módulos que mandam o pedal ao contrário. O pedal do chimbal (CC4) funciona como num chimbal de verdade: fechado, a nota do chimbal aberto vira fechado; meio aberto, o som aberto fica curto; e fechar o pedal abafa o chimbal que estava soando. Segurar o prato (aftertouch) abafa o prato.

**Bateria microfonada.** Cada microfone vira um canal de uma mesa, numa entrada da placa: nome, entrada, gate (corta o vazamento), equalizador, compressor, ganho, pan, medidor, mudo e solo. A mesa começa com uma microfonação típica de 8 canais (bumbo, caixa, chimbal, 3 tons e 2 overheads) e vai até 16. Microfones em entradas que a placa não tem ficam em silêncio, e a tela avisa.

Nos dois modos, **Efeitos da mixagem** mostra a pedaleira da bateria (compressor, equalizador e reverb na mixagem toda). Ritmo, looper e gravação funcionam igual às outras abas.

### Gravação

O cartão **Gravação**, no painel de baixo, grava o que você está tocando (tecla **R**). O resumo embaixo do botão (por exemplo "WAV 24 bits · estéreo · tudo") abre as opções rápidas:

- **Formato**: WAV (16, 24 ou 32 bits float), FLAC (16 ou 24 bits, sem perdas e cerca de 40% menor) ou MP3 (128 a 320 kbps).
- **O que gravar**, cada um num arquivo separado: **tudo o que você ouve** (instrumento, ritmo e looper), **só o instrumento com efeitos**, e o **sinal direto da placa, sem efeitos**, para refazer o timbre depois (reamp). Na bateria microfonada, o sinal direto é **multipista**: um arquivo por microfone ("01 Bumbo", "02 Caixa"…), numa pasta só da tomada, pronto para mixar em qualquer programa.
- Mono ou estéreo, e **começar o ritmo junto** com a gravação.

Os arquivos vão para a pasta de gravações (em Música\Corrosion, por padrão), com o nome do instrumento e a data. A gravação é escrita por uma thread separada, sem pesar no áudio; durante a captura o arquivo é sempre WAV e, ao parar, é convertido para FLAC ou MP3 se for o caso. Se o programa fechar no meio, o WAV fica salvo.

### Mixer e transmissão

A aba **Mixer**, depois das abas de instrumento, tem duas misturas separadas:

- **Você ouve**: o volume de cada programa no seu fone. É o mesmo volume do mixer do Windows, sem atraso.
- **Transmissão**: o que vai para a chamada ou a live, com um volume próprio para cada programa. Nada entra sem você ligar em **Vai**.

Para transmitir (Discord, Meet, Zoom, OBS, sites de transmissão):

1. Instale o [VB-CABLE](https://vb-audio.com/Cable/), gratuito, e reinicie o PC. O Windows só aceita um dispositivo de áudio novo com driver, por isso o cabo é instalado à parte.
2. Em **Mixer**, o **CABLE Input** já aparece escolhido. Ligue **Vai** nos programas que devem ir e depois **No ar**.
3. No app da chamada, escolha **CABLE Output** como microfone. Não compartilhe o som do computador, senão vai tudo junto e em dobro. Desligue a supressão de ruído e o cancelamento de eco.

Exemplo: música e jogo com **Vai** ligado, Discord desligado. Você ouve os três; a transmissão recebe só os dois primeiros.

**Mudo** e volume na coluna **Você ouve** não mudam a transmissão, exceto na linha do Corrosion, onde valem para as duas. Se o app só aceita um microfone, escolha o seu em **Microfone da fala** para a voz ir junto. A transmissão funciona também com o áudio do Corrosion desligado.

O controle por programa precisa do Windows 10 versão 2004 ou mais novo. As abas de um navegador contam como um programa só. Com o Corrosion em modo exclusivo ou ASIO, os outros programas podem ficar sem som na mesma placa.

### Atualizações

Ao abrir, o Corrosion procura uma versão nova (no máximo a cada 6 horas). Se houver, ele mostra as novidades e **pergunta** se você quer atualizar. Se você aceitar, ele baixa o `.exe` da mesma variante (WASAPI ou ASIO), confere tamanho e SHA-256 com o que o GitHub publicou, troca o próprio programa e pergunta se pode reiniciar. Você também pode responder **Agora não** (pergunta de novo na próxima abertura) ou **Pular esta versão**. Nada é baixado nem instalado sem a sua confirmação. Em Configurações > Sobre dá para desligar a procura ou procurar na hora.

Se o Corrosion estiver numa pasta protegida (como Arquivos de Programas), o Windows não deixa trocar o arquivo: o aviso explica e indica a página de download.

### Configurações

Tudo do app fica num lugar só (Ctrl+,):

- **Geral**: idioma (português ou inglês), tamanho da interface, restaurar a sessão ao abrir, ligar o áudio sozinho, instrumento inicial e Lá de referência do afinador.
- **Áudio**: placa de som, canal, taxa, buffer, margem, limitador e diagnóstico.
- **Gravação**: formato, qualidade, fontes e pasta.
- **Pastas**: onde ficam presets e gravações, e onde a janela de arquivos abre ao adicionar amps NAM, IRs e plugins VST3.
- **Atalhos** e **Sobre** (versão, atualizações e créditos).

### Atalhos

| Tecla | Faz |
|---|---|
| Espaço | botão principal do looper |
| R | gravar / parar a gravação |
| P | tocar / parar o ritmo |
| T | mostrar o afinador |
| B | som direto |
| M | mudo |
| Delete | remover o pedal selecionado |
| Ctrl + setas | mover o pedal selecionado |
| Ctrl + 1…5 | trocar de instrumento |
| Ctrl + S / Ctrl + O | salvar / abrir preset |
| Ctrl + , | configurações |

### Mudar a afinação sem mexer na guitarra

Adicione **Afinação (pitch)**: ele entra sozinho no começo da pedaleira, antes do amp, que é onde soa melhor. O knob **Semitons** muda de meio em meio tom (−1 = Eb, −2 = D, −4 = C…) e o painel do pedal mostra as notas de cada corda. **Ajuste fino** corrige em cents (útil para tocar junto com gravações fora do 440 Hz). Com **Mix** abaixo de 100% dá para misturar o som original, por exemplo para dobrar uma oitava.

O pitch shifter usa grãos sobrepostos com alinhamento de fase por correlação: precisão de ±1 cent, cerca de 8 ms de latência extra e consumo baixo de CPU. Notas isoladas, riffs e power chords soam limpos; acordes muito cheios podem ter uma leve ondulação.

### Ritmo, bateria e looper

O painel de baixo controla tudo que tem tempo:

- **Tocar/Parar** liga o relógio. Ajuste o **BPM** arrastando o número, ou clique em **Tap** três ou quatro vezes no ritmo da música.
- **Metrônomo** com o tempo forte acentuado e compasso de 2/4 a 7/4.
- **Bateria**: Pop, Rock, Balada, Metal, Punk, Funk, Disco, Hip-hop, Reggae, Bossa nova, Samba, Blues shuffle e Valsa, com quatro kits:
  - **Acústica**: bateria de verdade tocada com baquetas, microfone próximo misturado com overheads.
  - **Vassourinha**: o mesmo kit tocado com vassourinhas, bumbo captado por fora: ideal para bossa, jazz e baladas.
  - **Vintage**: kit retrô com microfone antigo; pratos com caráter de fita.
  - **Eletrônica**: bateria eletrônica clássica dos anos 80, sintetizada (bumbo com "boom" longo, chimbal metálico, palmas).

  Cada peça gravada tem três intensidades (nota fantasma, normal e acento) e repetições alternadas, com pequenas variações de volume a cada golpe, para não soar como máquina. O chimbal fechado abafa o aberto, como no instrumento real. As amostras ficam dentro do executável (cerca de 5 MB).
- **Editar ritmo** abre uma grade com 10 instrumentos (bumbo, caixa, aro, palmas, chimbal fechado e aberto, condução, prato, tom e surdo). Escolha o compasso e se cada tempo se divide em 4 (semicolcheias) ou 3 (tercinas). Clique numa casa para alternar entre **normal**, **acento** e **fantasma**; o botão direito apaga. Dá para partir de um estilo pronto e editar com o ritmo tocando.
- **Looper**: o botão principal (ou a tecla **Espaço**) faz Gravar → Fechar loop → Sobrepor → Parar de sobrepor. **Desfazer** tira a última sobreposição. Com o ritmo tocando e **Alinhar ao compasso** marcado, a gravação começa e termina no tempo 1, e o loop fica com compassos inteiros. O looper grava o instrumento já com os efeitos, até 60 segundos.

BPM, estilo, kit, volumes e o seu ritmo ficam salvos no preset.

### Linha de comando

```bash
corrosion presets/meu.json                    # abre já com um preset
corrosion --listar                            # lista drivers e dispositivos
corrosion --testar-placa 10                   # abre a placa sem interface e mostra latência/CPU/falhas
corrosion --render di.wav saida.wav meu.json  # processa um arquivo (testar timbre, medir CPU)
```

## Latência: o que esperar e como baixar

A latência mostrada é `buffer de entrada + buffer de saída + margem`. Com buffer 64 e margem 32 a 48 kHz ficam cerca de 3,3 ms, mais 1–2 ms do conversor da placa. Abaixo de ~10 ms a maioria das pessoas não percebe.

- **Windows sem ASIO**: o driver padrão do Corrosion é **WASAPI baixa latência**. Ele pede ao Windows 10/11 blocos menores que os 10 ms de sempre, e os outros programas (Discord, navegador) continuam funcionando. Entrada e saída rodam numa única thread sincronizada: o som que chega é processado e enviado na hora. Para o mínimo absoluto, escolha **WASAPI exclusivo** (a placa fica só para o Corrosion enquanto ele estiver ligado). A barra de status mostra os blocos que o Windows aceitou.
- No Linux, prefira JACK/PipeWire; ALSA puro fica mais alto.
- **Margem** (Configurações > Áudio): amostras extras entre entrada e saída. Deixe em 0–32; só aumente se ouvir estalos.
- **DSP %** perto de 100% ou o contador de **falhas** subindo = estalos. Aumente o buffer, ou troque o modelo NAM por um "lite"/"feather".
- Plugins VST3 que declaram latência própria aparecem com o número de amostras no título do bloco.

## Como funciona por dentro

- **Thread de áudio sem locks nem alocação.** A interface manda comandos (inserir/remover/mover bloco) por fila sem lock (`rtrb`); parâmetros são atômicos. Blocos removidos voltam por outra fila e são liberados fora da thread de áudio.
- **Entrada → saída**: o callback de entrada põe as amostras numa fila; o de saída puxa exatamente o que precisa. Se os relógios das placas divergirem, o excesso é descartado para a latência não crescer.
- **Sinal mono até onde dá**: gate, drive, amp e caixa processam só um canal; o estéreo só começa no primeiro efeito estéreo (chorus/delay/reverb/plugin). Isso economiza CPU.
- **IR com latência zero**: as primeiras 128 amostras da IR são convolvidas direto no tempo e o resto por FFT particionada (UPOLS). O atraso da parte FFT coincide com o início da cauda, então a convolução sai completa sem atraso extra (há teste comparando com a convolução direta).
- **NAM**: inferência em Rust puro pelo crate [`nam-rs`](https://crates.io/crates/nam-rs) (validado contra o NAM Core em C++). O volume é normalizado para −18 dB como no plugin oficial.
- **VST3**: hospedado pelo crate [`vst3-host`](https://crates.io/crates/vst3-host) com o runner de tempo real (sem lock no callback).

Estrutura:

```
src/main.rs          linha de comando
src/gui.rs           interface (egui): pedaleira, inspetor, barra superior
src/widgets.rs       knob, footswitch, medidor de LEDs, cabos
src/theme.rs         cores e fontes (Barlow Semi Condensed, licença OFL)
src/engine.rs        streams da placa, cadeia em tempo real, limitador, medidores
src/chain.rs         preset (JSON) e carregadores: .nam, .wav (IR), .vst3
src/dsp/effects.rs   efeitos nativos
src/dsp/convolver.rs convolução de latência zero
src/dsp/biquad.rs    filtros
src/dsp/resample.rs  reamostragem de IR
src/tuner.rs         afinador (YIN)
src/params.rs        parâmetros atômicos
```

Testes: `cargo test --release`.

## Limitações atuais

- No **Android**, a interface ainda é a mesma do PC, reduzida para caber na tela: funciona bem no tablet e fica pequena no celular. Uma versão pensada para toque vem nas próximas versões.

- Em **Tocar junto**, o mesmo instrumento não pode ser ligado duas vezes (duas guitarras, por exemplo), e a remoção de chiado vale só para o principal.
- A **janela gráfica dos plugins VST3** ainda não abre: os parâmetros aparecem como controles deslizantes no bloco. Os valores alterados são salvos no preset.
- O NAM **não é reamostrado**: se a placa estiver em 44,1 kHz e o modelo for de 48 kHz, aparece um aviso. Deixe a placa em 48 kHz.
- VST2, CLAP e AU não são lidos (VST3 cobre a grande maioria dos plugins no Windows/Linux).
- O pitch shifter soma alguns milissegundos (até um ciclo da nota mais a varredura do grão), e acordes muito cheios podem ondular um pouco.
- O looper é apagado ao trocar de placa de som ou reiniciar o áudio.
- O MIDI é lido no começo de cada bloco de áudio: com buffer de 128 amostras a 48 kHz, isso soma no máximo 2,7 ms.
- A afinação automática e as harmonias seguem uma nota por vez (voz, sax, linhas de baixo) e somam cerca de 10 ms de atraso.
- As gravações saem na taxa de amostragem da placa (o MP3 acima de 48 kHz é convertido para 48 kHz).

## Créditos

As amostras de bateria vêm dos kits **Unruly Drums** e **Gogodze Phu Vol II**, da [Karoryfer Samples](https://www.karoryfer.com/), liberados em domínio público (CC0 1.0). O script `tools/build_kit.py` mostra como foram recortadas e mixadas.

A codificação MP3 usa o [LAME](https://lame.sourceforge.io) (LGPL) e a FLAC, o [flacenc](https://crates.io/crates/flacenc).
