# Corrosion 🎸

![Interface do Corrosion](docs/interface.png)

Rig de guitarra em tempo real escrito em Rust: você liga a guitarra na placa de som e toca pelo PC, com **amps NAM**, **caixas por IR**, **plugins VST3** e efeitos nativos, tudo com foco em **baixa latência**.

## Download (Windows)

Baixe o `.exe` na página [Releases](../../releases):

- **`corrosion-windows-wasapi.exe`**: funciona em qualquer PC, com latência maior.
- **`corrosion-windows-asio.exe`**: latência baixa; precisa do driver ASIO da sua placa (ou ASIO4ALL/FlexASIO).

É só executar, não precisa instalar. O Windows pode mostrar o aviso do SmartScreen porque o executável não é assinado: clique em "Mais informações" → "Executar assim mesmo".

## Formatos que ele lê

| Formato | Para quê | Por que este |
|---|---|---|
| **`.nam`** (Neural Amp Modeler) | amps, pedais, amp+caixa | Formato aberto e gratuito que virou o padrão de captura de amps. Milhares de capturas grátis no [TONE3000](https://www.tone3000.com). Lê WaveNet (A1), LSTM e o novo **A2**. |
| **`.wav`** (IR) | caixa/gabinete, microfonação | Padrão universal de IR de caixa. Mono ou estéreo, 16/24/32 bits ou float, qualquer taxa (é reamostrada na carga). |
| **`.vst3`** | qualquer efeito de terceiros | O formato de plugin mais usado no Windows e no Linux. Funciona com reverbs, delays, compressores e até sims de amp comerciais. |

Efeitos nativos (sem arquivo): **Afinação (pitch shifter)** para tocar em Eb, D, C… sem mexer nas tarraxas, Noise Gate, Compressor, Drive (overdrive/distorção/fuzz com anti-aliasing ADAA), Equalizador paramétrico, Caixa simples (filtros), Chorus, Delay (com ping-pong) e Reverb.

Extras: afinador cromático, medidores de entrada/saída, medidor de carga do DSP, limitador de proteção na saída, presets em JSON.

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

## Como usar

1. Clique em **Placa de som** (canto superior direito): escolha driver, entrada, o **canal onde o instrumento está ligado**, saída, taxa (**48000 Hz**, a taxa da maioria dos `.nam`) e buffer (comece com 128; desça para 64 ou 32 se o PC aguentar). Clique em **Aplicar**.
2. Clique em **Ligar**.
3. A cadeia aparece como uma **pedaleira**: o sinal vai da Entrada, à esquerda, até a Saída, à direita. Use **Adicionar** para colocar um amp NAM, uma caixa por IR, um plugin VST3 ou um efeito do Corrosion.
4. Gire os knobs arrastando para cima ou para baixo, ou com a roda do mouse. **Shift** dá ajuste fino e **duplo clique** volta ao valor padrão. O footswitch liga e desliga o pedal.
5. Clique num pedal para abrir todos os controles dele embaixo da pedaleira, e também para mover ou remover o pedal.
6. Ajuste o **Ganho** (no topo) para o medidor de entrada chegar perto do amarelo nas palhetadas fortes. O **Volume** vai até +36 dB; o limitador de proteção (na janela da placa de som) segura picos acima de −1 dBFS.
7. **Salvar** guarda tudo num `.json`. Caminhos relativos no preset valem a partir da pasta do próprio preset.

Uma cadeia típica: Gate → (Drive) → Amp NAM → Caixa IR → Delay → Reverb. Se o seu `.nam` já inclui a caixa (captura "full rig"), não use IR.

### Mudar a afinação sem mexer na guitarra

Adicione **Afinação (pitch)**: ele entra sozinho no começo da pedaleira, antes do amp, que é onde soa melhor. O knob **Semitons** muda de meio em meio tom (−1 = Eb, −2 = D, −4 = C…) e o painel do pedal mostra as notas de cada corda. **Ajuste fino** corrige em cents (útil para tocar junto com gravações fora do 440 Hz). Com **Mix** abaixo de 100% dá para misturar o som original, por exemplo para dobrar uma oitava.

O pitch shifter usa grãos sobrepostos com alinhamento de fase por correlação: precisão de ±1 cent, cerca de 8 ms de latência extra e consumo baixo de CPU. Notas isoladas, riffs e power chords soam limpos; acordes muito cheios podem ter uma leve ondulação.

### Linha de comando

```bash
corrosion presets/meu.json                    # abre já com um preset
corrosion --listar                            # lista drivers e dispositivos
corrosion --testar-placa 10                   # abre a placa sem interface e mostra latência/CPU/falhas
corrosion --render di.wav saida.wav meu.json  # processa um arquivo (testar timbre, medir CPU)
```

## Latência: o que esperar e como baixar

A latência mostrada é `buffer de entrada + buffer de saída + margem`. Com buffer 64 e margem 32 a 48 kHz ficam cerca de 3,3 ms, mais 1–2 ms do conversor da placa. Abaixo de ~10 ms a maioria das pessoas não percebe.

- Use ASIO (Windows) ou JACK (Linux). WASAPI e ALSA puro ficam mais altos.
- **Margem** (janela Placa de som): amostras extras entre entrada e saída. Deixe em 0–32; só aumente se ouvir estalos.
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

- A **janela gráfica dos plugins VST3** ainda não abre: os parâmetros aparecem como controles deslizantes no bloco. Os valores alterados são salvos no preset.
- O NAM **não é reamostrado**: se a placa estiver em 44,1 kHz e o modelo for de 48 kHz, aparece um aviso. Deixe a placa em 48 kHz.
- VST2, CLAP e AU não são lidos (VST3 cobre a grande maioria dos plugins no Windows/Linux).
- Testado no Linux. No Windows deve compilar igual, mas não foi testado.
