# NEXUS

Converse e compartilhe a tela em até 4K, com quantos FPS o seu monitor tiver. Salas por link, sem conta. Grátis e de código aberto, para **Windows** e **Android**.

**[Baixar para Windows](https://github.com/EliaxZen/nexus/releases/latest/download/NEXUS-Windows.exe)** · **[Baixar para Android](https://github.com/EliaxZen/nexus/releases/latest/download/NEXUS-Android.apk)**

Depois de instalado, o app avisa quando sai versão nova e se atualiza ali mesmo.

## Como funciona

1. Diga seu nome e crie uma sala.
2. Mande o link. Quem abrir entra direto.
3. Fale e compartilhe a tela.

| | |
|---|---|
| **O que dá para transmitir** | Um monitor, uma janela, metade da tela ou o centro em 16:9, com ou sem o som do PC |
| **Resolução** | Nativa, 4K, 1440p, 1080p ou 720p |
| **FPS** | Máximo do monitor, 30, 60, 120, 144 ou 240 |
| **Prioridade** | Automática, nitidez, fluidez ou taxa de bits manual, até 300 Mbps |
| **Som** | Volume de cada pessoa, da tela e do microfone; tira o ruído e deixa só a voz; filtros, equalizador e avisos |
| **Chat** | Texto, emojis e links entre quem está na sala. Nada fica guardado: some quando ela esvazia. Quem entra depois recebe as últimas 200 mensagens |
| **Reações** | Oito, com nome e som, por cima da tela transmitida. O som tem volume próprio e dá para desligar |
| **Perfil** | Nome, cor, status e foto, com recorte. Sem foto, aparecem as iniciais. Dá para mudar no meio da chamada |
| **Conta Google** | Opcional. Leva perfil e preferências para os seus outros aparelhos |
| **No celular** | Falar, assistir e transmitir a tela com o som dos apps (Android 10 ou mais novo) |

### Por que é grátis

Não existe servidor do NEXUS. Os aparelhos se ligam direto uns aos outros, com criptografia de ponta a ponta. Quando a rede não deixa, os dados passam, ainda cifrados, pelos retransmissores públicos do projeto [iroh](https://iroh.computer), que são bem mais lentos: a conversa segue normal, mas a tela fica simples. O app mostra no topo da sala se a conexão é direta.

O preço disso é o upload: **quem transmite envia uma cópia para cada pessoa que assiste**. A 40 Mbps, três pessoas assistindo usam 120 Mbps. O app mostra a conta antes de começar. Por isso as salas funcionam melhor com até cinco pessoas.

### O que pesa para 4K em muitos FPS

- Placa de vídeo com codificador (NVIDIA, AMD ou Intel) e driver em dia. Sem ela, o processador faz o trabalho e 4K engasga.
- Quem assiste também precisa de um aparelho que dê conta de mostrar 4K nesse ritmo.
- Cabo de rede em vez de Wi-Fi, dos dois lados.

### O app fechava ao transmitir no Windows?

Era um defeito nosso, presente na 0.1.0 e na 0.2.0. A causa e a correção estão em [docs/falha-ao-transmitir.md](docs/falha-ao-transmitir.md).

### O antivírus acusou o app?

Pode ser engano, mas confira antes: cada versão traz o `SHA256SUMS.txt` e um atestado de que saiu deste repositório. O passo a passo está em [docs/defender.md](docs/defender.md). Não desligue o antivírus nem crie exclusões.

### Privacidade

O link é a chave da sala: quem tem o link entra. O código fica depois do `#`, parte que o navegador não envia a servidor nenhum. Numa conexão direta, os participantes conseguem ver o endereço IP uns dos outros. Nome, cor, status e foto vão só para quem está na sala com você. A foto é redesenhada em 256×256 antes de sair do aparelho, então local, data e modelo da câmera não vão junto. Quem recebeu pode guardar uma cópia. Salas recentes, preferências e o volume que você deu a cada pessoa ficam só no aparelho; dá para desligar as salas recentes em Configurações > Privacidade. As mensagens do chat ficam só na memória de quem está na sala; quem entra depois com o link recebe até 200 das anteriores. Os atalhos do Windows só consultam as teclas que você escolheu, e só durante a chamada.

A conta Google é opcional. Com ela, perfil e preferências ficam numa pasta só do NEXUS no **seu** Google Drive; o app não enxerga seus outros arquivos. A chave do aparelho nunca sobe, e as salas recentes só com uma opção separada. Dá para apagar tudo da conta em Configurações. O texto completo está em [privacidade](https://eliaxzen.github.io/nexus/privacidade.html).

O app guarda um registro técnico no próprio aparelho para ajudar a corrigir falhas. Ele não contém mensagens, nomes, convites nem endereços, e **nada é enviado sozinho**: se o app cair, ele mostra o relatório inteiro e você decide se copia, compartilha ou publica no GitHub. Dá para ver e apagar em Configurações > Diagnóstico. Detalhes em [docs/diagnostico.md](docs/diagnostico.md).

## Quer mexer no código?

Veja o [CONTRIBUTING.md](CONTRIBUTING.md). As escolhas de áudio, com medições, estão em [docs/audio.md](docs/audio.md). O visual inteiro está em [`app/ui`](app/ui) e dá para mudar cores e textos sem saber Rust.

## O que vem depois:

- Quem assiste poder pedir uma qualidade menor
- Desenhar o 4K direto na placa de vídeo
- AV1
- iPhone, Mac e Linux

## Licença

[GPL-3.0-or-later](LICENSE). Interface feita com [Slint](https://slint.dev), vídeo com [FFmpeg](https://ffmpeg.org) e x264, fonte [Geist](app/ui/fonts/Geist-LICENSE.txt) (OFL), reações do [Fluent Emoji](https://github.com/microsoft/fluentui-emoji), da Microsoft ([MIT](app/ui/icons/reactions/LICENSE.txt)).
