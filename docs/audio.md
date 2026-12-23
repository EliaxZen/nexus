# Áudio: pesquisa, medições e escolhas

O que os outros apps oferecem, o que foi medido aqui e o que entrou no NEXUS. Dezembro de 2026.

## O que estava errado na 0.1.0

A leitura do código e as medições mostraram mais defeito do que falta de recurso:

| Problema | Efeito |
|---|---|
| O volume automático estava ligado só no nome: a parte que ajusta vinha desligada na biblioteca | Microfone baixo continuava baixo. Uma voz a -46 dB chegava a -46 dB |
| Cada pacote já levava uma cópia do anterior, mas quem recebia jogava fora | Perda de internet virava falha audível |
| Espera fixa de 60 ms que crescia até 240 ms e então cortava 180 ms de fala | Atraso crescente e palavras comidas |
| Voz tratada a 32 kHz e taxa convertida por conta linear | Menos agudos |
| Lista de aparelhos lida só ao abrir | Fone plugado depois não aparecia |
| Nenhum ajuste de som dentro da sala | Era preciso sair da conversa |

## Medições

Fala sintética a 48 kHz e ruídos reais do [projeto RNNoise](https://media.xiph.org/rnnoise/). Nota PESQ de faixa larga, de 1 a 4,6. São simulações no computador, não uma pesquisa com ouvintes.

**Pacotes perdidos** (a rajada média é de 3 pacotes)

| Perda | 0.1.0 | Agora, sem gastar mais rede | + 1 cópia | + 2 cópias |
|---|---|---|---|---|
| 0% | 4,43 | 4,32 | 4,32 | 4,32 |
| 2% | 3,79 | 4,38 | 4,39 | 4,39 |
| 5% | 3,30 | 4,26 | 4,37 | 4,37 |
| 10% | 2,73 | 4,06 | 4,37 | 4,40 |
| 20% | 1,93 | 3,58 | 4,21 | 4,39 |
| 10% em rajada | 2,26 | 3,13 | 3,46 | 3,69 |

**Ruído** (PESQ, e o que sobra nas pausas da fala)

| Ruído | Sem limpeza | 0.1.0 | "Só a voz" |
|---|---|---|---|
| Fundo constante | 1,17 / -36 dB | 1,61 / -50 dB | 1,99 / -77 dB |
| Teclado e batidas | 1,22 / -30 dB | 1,34 / -36 dB | 1,76 / -68 dB |
| Variado | 1,52 / -34 dB | 2,08 / -48 dB | 2,33 / -69 dB |

**Volume automático:** vozes a -46, -38 e -18 dB passaram a chegar a -23, -23 e -19 dB.

**Taxa:** 24 kbps tirou 4,30 e 64 kbps tirou 4,43. O modo Economia perde pouco em fala. A rede do Opus que "embeleza" taxas baixas custou cinco vezes mais processador pela mesma nota e ficou desligada.

**Atraso variável:** no cabo, a espera média caiu de 55 para 36 ms. Numa rede ruim simulada os cortes caíram de 12 para 5, mas a espera subiu de 144 para 200 ms: não há mágica, é troca. Por isso existe a opção "Rede instável".

## O que os outros oferecem

| Recurso | Onde existe | No NEXUS |
|---|---|---|
| Volume por pessoa até 200% e silenciar só para mim | Discord¹, Telegram² | Sim, guardado por pessoa |
| Ganho do microfone, volume geral | Discord¹, [Mumble](https://www.mumble.info/documentation/user/audio-settings/) | Sim |
| Isolar a voz por rede neural | Discord (Krisp), [Teams](https://support.microsoft.com/en-gb/teams/meetings/voice-isolation-in-microsoft-teams-calls-and-meetings), Mumble (RNNoise) | Sim |
| Som original para música | [Zoom](https://teamdynamix.umich.edu/TDClient/30/Portal/KB/Article/1316/Zoom-Enabling-Original-Sound-Music-and-Professional-Audio-Settings) | Sim, em estéreo |
| Sempre, ao falar ou ao apertar | Discord¹, Mumble | Sim, com tecla global no Windows |
| Som espacial | [Teams](https://support.microsoft.com/en-us/office/spatial-audio-in-teams-meetings-547b5f81-1825-4ee1-a1cf-f02e12db4fdb), Mumble | Sim, simples: cada voz de um lado |
| Abaixar outro som quando alguém fala | Discord¹, Windows | Só o som da tela transmitida |
| Colchão adaptativo e cópias de segurança | [Chrome](https://webrtchacks.com/red-improving-audio-quality-with-redundancy/) | Sim |
| Som interno do celular na transmissão | [Android 10+](https://developer.android.com/media/platform/av-capture) | Sim |

¹ A ajuda do Discord bloqueia leitura automática; a informação veio de guias de terceiros. ² Do [rastreador do Telegram](https://bugs.telegram.org/c/1000).

## Peças escolhidas

| Peça | Licença | Por quê |
|---|---|---|
| [neteq](https://crates.io/crates/neteq) | (MIT ou Apache-2.0) e BSD-3 | Porte do colchão adaptativo do Chrome, conferido amostra por amostra com o original |
| [Opus 1.6.1](https://opus-codec.org/demo/opus-1.6) com PLC neural | BSD-3 | Esconde perdas; soma cerca de 1,4 MB ao download |
| [nnnoiseless](https://crates.io/crates/nnnoiseless) | BSD-3 | RNNoise em Rust: perto de 1% de um núcleo no computador de teste |
| [sonora](https://crates.io/crates/sonora) | BSD-3 | Eco, ruído leve e volume automático do WebRTC; já era usada |

## Como funciona

- **Cópias só quando precisa.** Quem ouve conta a perda uma vez por segundo. Quem fala repete 1 quadro com alguma perda, 2 a partir de 8%, e volta ao normal depois de 20 s calmos.
- **Conversa com a 0.1.0.** No fim da primeira mensagem vai um `Extra` com o que o app entende. A versão antiga ignora o que sobra, e a falta dele identifica a antiga. O mesmo mecanismo serve para as próximas novidades sem trocar o `ALPN`.
- **A pausa aparece no relógio.** O quadro leva a hora em que foi gravado, então microfone desligado não parece atraso da rede.
- **A placa de som só copia.** Decodificar e misturar acontece em outra thread.
- **Android, rota automática:** som de mídia, com a melhor qualidade no fone Bluetooth e o microfone do celular. Escolher outra rota abre o som como ligação, que é o que libera o ouvido e o microfone do fone, com qualidade menor no Bluetooth clássico.

## O que ficou de fora

- **Abaixar o volume dos outros programas do PC:** se o app cair no meio, o Windows guarda o volume baixo.
- **Painel de sons e gravação da conversa:** o primeiro combina melhor com reações; a segunda pede cuidado com consentimento.
- **DRED** (recuperar até 1 s perdido): já vem no Opus compilado, mas exige mais atraso para ajudar.
- **Atalho com jogo em modo administrador:** o Windows não deixa um programa comum ver as teclas; só abrindo o NEXUS também como administrador.
