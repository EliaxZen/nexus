# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

A mesma interface em Slint roda no Windows e no Android. Os dois têm o mesmo peso, e cada um segue os costumes do seu sistema.

## Users

Grupos pequenos, de até cinco pessoas, que querem falar e mostrar a tela. Jogar com amigos e usar para trabalho ou estudo têm a mesma importância.

## Product Purpose

Conversar e compartilhar a tela em até 4K, no máximo de FPS do monitor, com salas por link e sem conta. Entrar tem que levar segundos. Grátis e de código aberto.

## Positioning

Não existe servidor do NEXUS: os aparelhos se ligam direto, com criptografia de ponta a ponta, e nenhum limite artificial de resolução ou FPS é imposto.

## Operating Context

Alguém cria uma sala, manda o link, quem abre entra direto, e a conversa e a transmissão começam. No computador dá para transmitir monitor, janela ou parte da tela, com ou sem o som do PC. No celular dá para falar, assistir e transmitir a tela do aparelho, também em segundo plano.

## Capabilities and Constraints

- Quem transmite envia uma cópia por espectador, e o app mostra o upload necessário antes de começar.
- Sem conexão direta, a voz continua boa e a tela fica simples. O app mostra se a conexão é direta.
- Interface em Slint, sem navegador embutido. O visual fica em `app/ui`.
- Fora desta versão: contas, mensagens de texto, câmera, gravação, iPhone e Mac.

## Brand Commitments

Preservar:

- Nome NEXUS, logo e ícone atuais.
- Paleta atual, com temas claro e escuro (`app/ui/theme.slint`).
- Fonte Geist.
- Textos em português, diretos e simples.

## Evidence on Hand

Código e textos do próprio app, `README.md` e `docs/superpowers/specs/2026-12-22-nexus-design.md`. Não há depoimentos, números de usuários nem estudos: não inventar.

## Product Principles

1. Entrar em uma sala leva segundos, sem cadastro.
2. A conversa vem primeiro: com rede ruim, cai a qualidade do vídeo, não a voz.
3. Mostrar o custo e o estado real (upload, tipo de conexão) antes que virem surpresa.
4. Leve e gratuito, sem limites artificiais.
