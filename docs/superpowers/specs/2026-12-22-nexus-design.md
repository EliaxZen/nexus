# NEXUS: desenho

Este é o "prompt perfeito" do projeto: o que construir, por quê e como saber que ficou certo. Segue o método [superpowers](https://github.com/obra/superpowers) (ideia, desenho, plano, código).

## Objetivo

Um app de conversa para PC e celular, leve e 100% gratuito, em que a tela pode ser transmitida em 4K no máximo de FPS que o monitor entregar. O visual parte do protótipo NEXUS Obsidian.

## Decisões

| Decisão | Motivo |
|---|---|
| Salas por link, sem contas nem servidores ao estilo Discord | Entrar tem que levar segundos, e conta exige um servidor que alguém paga |
| Aparelhos ligados direto (iroh, QUIC) | Custo zero, menor atraso e criptografia de ponta a ponta |
| Tudo nativo em Rust com Slint | Sem navegador embutido: menos memória e a mesma interface no Windows e no Android |
| FFmpeg estático e mínimo | Um codificador por marca de placa de vídeo (NVENC, AMF, Media Foundation) sem instalar nada |
| H.264 até 1440p, HEVC acima | H.264 toca em qualquer aparelho; HEVC poupa upload em 4K |
| Atualização assinada (Ed25519) vinda do GitHub Releases | Hospedagem gratuita, e um arquivo trocado no caminho é recusado |
| GPL-3.0-or-later | Exigida pelo uso gratuito do Slint e pelo x264 |

## Requisitos

1. Criar uma sala, copiar o link e outra pessoa entrar por ele, sem cadastro.
2. Transmitir monitor, janela ou parte da tela, com ou sem o som do PC, sem eco das vozes.
3. Resolução nativa, 4K, 1440p, 1080p ou 720p. FPS no máximo do monitor, 30, 60, 120, 144 ou 240. Nenhum limite artificial.
4. Mostrar antes de transmitir quanto de upload vai usar.
5. Rede ruim derruba qualidade, não a conversa: o vídeo pula quadros e a taxa desce; a voz segue.
6. A sala sobrevive à saída de quem a criou.
7. No Android: falar, assistir e transmitir a tela, também em segundo plano.
8. Os dois apps se atualizam por dentro.
9. Cada pessoa controla o próprio som e o volume de cada um que ouve, sem sair da sala. Detalhes em `docs/audio.md`.
10. Uma queda deixa rastro no aparelho e a pessoa decide se envia. Detalhes em `docs/diagnostico.md`.

## Fora desta versão

Contas, mensagens de texto, câmera, gravação, iPhone, Mac, transmissão a partir do Linux, qualidade diferente por espectador, AV1.

## Limites conhecidos

- Quem transmite envia uma cópia por espectador. A sala é pensada para até cinco pessoas.
- Sem conexão direta, o retransmissor público entregou cerca de 0,6 Mbps nas medições (`cargo run --release --example retransmissor`). A voz passa bem; a tela fica simples.
- A cor é convertida no processador de quem assiste. Em 4K isso custa perto de 18 ms por quadro sem ajuda da placa de vídeo, então 4K acima de 60 FPS depende muito do aparelho que recebe.
