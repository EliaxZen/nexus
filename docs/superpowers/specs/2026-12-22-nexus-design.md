# NEXUS: desenho

Este é o "prompt perfeito" do projeto: o que construir, por quê e como saber que ficou certo. Segue o método [superpowers](https://github.com/obra/superpowers) (ideia, desenho, plano, código).

## Objetivo

Um app de conversa para PC e celular, leve e 100% gratuito, em que a tela pode ser transmitida em 4K no máximo de FPS que o monitor entregar. O visual parte do protótipo NEXUS Obsidian.

## Decisões

| Decisão | Motivo |
|---|---|
| Salas por link, sem conta obrigatória nem servidor nosso | Entrar tem que levar segundos, e servidor alguém paga |
| Captura e codificação do Windows num processo separado | Um driver ruim derruba a transmissão, nunca a conversa |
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
11. Falha ao transmitir mostra o motivo e mantém a conversa. Se um codificador cai, o próximo assume.
12. Dentro da chamada dá para voltar ao início e abrir configurações sem cortar voz nem tela.
13. Chat e reações entre quem está na sala.
14. Foto e perfil; login com Google **opcional**, só para guardar perfil e preferências.

## Chat, reações e perfil: como vai funcionar

O protocolo muda uma única vez, na etapa 4, já com foto, chat e reações.

- **Compatibilidade:** continua `nexus/1`. O `Extra` no fim da primeira mensagem, que a 0.1 ignora, ganha um campo com o que cada lado entende. `Profile`, `State` e as mensagens atuais não mudam de formato; as novas entram no fim de `Msg` e só vão para quem declarou que as entende. Quem tem versão antiga segue com voz e tela, e o app avisa que aquela pessoa não vê o chat.
- **O `Extra` precisa crescer sem quebrar a 0.2**, que lê só o primeiro byte: os campos novos vão depois dele, e a falta deles vale zero. Há teste para as três versões.
- **Chat:** texto de até 2.000 caracteres, com limite de mensagens por pessoa. O texto vai para a tela como texto puro; link só abre com toque, se for `http` ou `https`.
- **Links** aparecem num botão com o endereço inteiro, debaixo da mensagem. O texto em si nunca é interpretado.
- **Histórico:** fica na memória de quem está na sala e some quando ela esvazia. Quem entra depois recebe as últimas 200 mensagens de uma pessoa presente. O app diz isso no chat. Essas mensagens antigas passam por quem as repassa, que poderia alterá-las; por isso aparecem marcadas como repassadas. Quem cai e volta pede de novo, e o que já tinha não se repete.
- **Reações:** uma lista fixa de números, não texto livre; o som é escolha de quem ouve. Freio em quem manda e em quem recebe, e outro só para o som. Reação de quem você silenciou aparece sem som.
- **Cartão** (nome, cor, status e número da foto): pode mudar com a sala aberta.
- **Foto:** 256×256, recodificada no aparelho (o que elimina o EXIF), em fluxo próprio com limite de 64 KB, pedida só quando o resumo dela muda. Quem recebe decodifica com limite de tamanho.
- **Google** ([detalhes](../../google.md))**:** guarda perfil e preferências na pasta oculta do app no Drive da pessoa. Compara o que há aqui, o que há lá e o que era igual da última vez. A chave do aparelho nunca sobe; salas recentes, só com opção separada.

## Fora desta versão

Conta obrigatória, histórico de mensagens guardado, câmera, gravação, iPhone, Mac, transmissão a partir do Linux, qualidade diferente por espectador, AV1.

## Limites conhecidos

- Quem transmite envia uma cópia por espectador. A sala é pensada para até cinco pessoas.
- Sem conexão direta, o retransmissor público entregou cerca de 0,6 Mbps nas medições (`cargo run --release --example retransmissor`). A voz passa bem; a tela fica simples.
- A cor é convertida no processador de quem assiste. Em 4K isso custa perto de 18 ms por quadro sem ajuda da placa de vídeo, então 4K acima de 60 FPS depende muito do aparelho que recebe.
