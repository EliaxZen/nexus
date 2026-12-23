# Diagnóstico: o que o app anota e como um relatório chega até nós

## O que fica no aparelho

Na pasta de dados do app, em `logs/` (no Windows, `%APPDATA%\nexus\logs`):

| Arquivo | Conteúdo |
|---|---|
| `nexus.log`, `nexus.1.log`… | O que aconteceu. Gira a cada 1 MB e guarda 4 |
| `andamento` | Existe só com o app aberto. Diz qual operação arriscada está em curso |
| `queda.txt` | Escrito na hora por um panic ou por uma falha em driver ou FFmpeg |

Antes de cada passo que entra num driver (abrir cada codificador, primeiro quadro, som do PC, ler a placa de vídeo), a etapa vai para o disco. Se o app morrer sem conseguir anotar nada, sobra pelo menos onde ele estava. **Etapa preenchida e nenhuma falha anotada** é o sinal de que outro programa o encerrou, como um antivírus.

A captura e a codificação do Windows rodam num processo separado (`core/src/sender.rs`). Se ele cai, a conversa continua, o app tenta o codificador seguinte e o registro ganha uma linha `transmissor: queda: …` com o módulo e a posição. Se alguém de fora o encerra, o app não insiste e diz isso.

**Configurações > Diagnóstico > Testar transmissão** abre cada codificador sozinho por dois segundos, confere a imagem que saiu e mostra o resultado. Serve para achar um driver ruim sem precisar de outra pessoa. O mesmo teste roda com `nexus.exe --testar-transmissao`.

Todo texto passa por `clean` antes de ser gravado: saem convites, identidades de aparelho, tokens, e-mails, IPs e o nome da pasta do usuário. O código também não registra nome, mensagem nem título de janela. Os testes em `core/src/diag.rs` conferem isso.

Não gravamos minidump: ele leva pedaços da memória do processo, onde podem estar a chave da sala e o que foi conversado. Módulo e posição de cada chamada bastam para achar a linha com os símbolos do mesmo build.

## Opções comparadas

**Capturar falha nativa**

| Opção | Licença | Windows (`-gnu`) | Android | Escolha |
|---|---|---|---|---|
| [crash-handler](https://github.com/EmbarkStudios/crash-handling) 0.8 | MIT/Apache-2.0 | **Não liga**: falta `_invoke_watson` no mingw (testado) | Sim | Android e Linux |
| `SetUnhandledExceptionFilter` do Windows | — | Sim (testado no Wine) | — | Windows |
| [minidumper](https://github.com/EmbarkStudios/crash-handling) e [sentry-rust-minidump](https://github.com/timfish/sentry-rust-minidump) | MIT/Apache-2.0 | Usam o `crash-handler` | — | Não: minidump é sensível |
| [ApplicationExitInfo](https://developer.android.com/reference/android/app/ApplicationExitInfo) | — | — | Android 11+ | Sim, pega também "parou de responder" |

**Receber relatórios**

| Opção | Custo | Limite | Precisa de | Escolha |
|---|---|---|---|---|
| Issue do GitHub já preenchida | Grátis | Endereço de uns 8 mil caracteres; o relatório vai resumido | Conta no GitHub de quem envia | **Sim** |
| Compartilhar ou salvar o texto | Grátis | Nenhum | Nada | **Sim** |
| [GlitchTip](https://glitchtip.com/pricing) hospedado | Grátis | 1.000 eventos por mês | Conta sua; dados num servidor de terceiros | Se um dia houver muitos usuários |
| [Sentry](https://sentry.io/pricing) | Grátis | 5.000 erros por mês e 1 usuário, segundo fontes de terceiros | Idem | Não |

A issue do GitHub ganhou porque não custa, não guarda token no app, não manda nada escondido e a pessoa lê tudo antes. O lado ruim é ser pública e pedir conta; quem não tem compartilha o texto por onde quiser.

## Testar de propósito

`NEXUS_QUEDA=panic`, `nativa`, `thread` ou `fora` derruba o app logo ao abrir. Na abertura seguinte ele oferece o relatório.

`NEXUS_QUEDA=abrir:h264_nvenc` ou `quadro:libx264` derruba só o processo de transmissão, ao abrir aquele codificador ou depois de três quadros.
