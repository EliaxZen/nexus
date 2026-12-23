# Por que o app fechava ao transmitir no Windows

**Versões atingidas:** 0.1.0 e 0.2.0. Acontecia em toda transmissão, com qualquer placa de vídeo.

## A causa

Ao começar a capturar, o FFmpeg dá nome à thread dele com `swprintf(destino, tamanho, formato, …)`. Na biblioteca do mingw-w64 11, que vem no Ubuntu e entra no nosso executável, a função por trás (`__mingw_swprintf`) recebe `(destino, formato, …)`, sem o tamanho. No mingw-w64 14 ela recebe o tamanho.

O `tools/build-ffmpeg.sh` compilava o FFmpeg com os cabeçalhos da 14, que têm a captura do Windows, e o programa era ligado com a biblioteca da 11. O tamanho, um número pequeno, era lido como o endereço do formato. Resultado: acesso inválido (`0xc0000005`) e o processo inteiro caía.

O compilador e o ligador não têm como perceber: o nome da função é o mesmo.

## Como foi achada

O teste num Windows de verdade no CI derrubou o processo de transmissão, e o registro trouxe o endereço. O código naquele ponto é a leitura do formato dentro de `__mingw_pformat`. O mesmo trecho e a mesma troca estão nos executáveis publicados.

## Conferir num PC que caiu

Visualizador de Eventos > Logs do Windows > Aplicativo > erro com origem **Application Error**, de `nexus.exe`. Se for esta falha:

| Versão | Módulo com falha | Código da exceção | Deslocamento da falha |
|---|---|---|---|
| 0.1.0 | `nexus.exe` | `0xc0000005` | `0x0000000001c179c1` |
| 0.2.0 | `nexus.exe` | `0xc0000005` | `0x0000000001ebe7e1` |

Outro valor significa outra falha.

## Confirmado num PC afetado

Em 23/12/2026, num Windows 11 com RTX 5070 (driver 32.0.16.2147), as duas quedas registradas tinham exatamente os deslocamentos da tabela. Com o pacote do CI feito do commit `933843b`:

- NVENC (H.264 e HEVC) e x264 funcionam em 2560×1440.
- Duas instâncias na mesma sala: monitor em HEVC com o som do PC, imagem recebida do outro lado. Encerrar à força o processo da transmissão não derruba a conversa.
- O Media Foundation não abre nessa placa: `Could not create the texture (80070057)`. O FFmpeg 9.1 oficial dá o mesmo erro com os mesmos filtros. Ali não faz falta, porque o NVENC vem antes. Em placa Intel, que depende dele, falta testar; o x264 é o plano B.

Placas AMD e Intel continuam sem teste.

## E o Defender?

Nesse PC ele não fechou o app. Acusou só o instalador baixado da 0.1.0 (`Trojan:Win32/Bearfoos.A!ml`), 7 segundos **depois** da queda, e não registrou nada perto da queda da 0.2.0. O pacote novo não foi acusado, mas chegou pelo `gh`, sem a marca de arquivo baixado pelo navegador: isso não prova que o aviso acabou.


Esta falha explica o fechamento sem o Defender. O aviso dele pode ter vindo do arquivo, que é novo e sem assinatura, ou da própria queda. São coisas separadas: veja [defender.md](defender.md).

## O que mudou

- Da versão 14 só entram os cabeçalhos da captura. Os da biblioteca C são os do sistema, iguais aos da biblioteca ligada.
- A montagem do FFmpeg para se a função trocada aparecer de novo.
- A captura roda num processo separado: outra falha assim não derruba a conversa.
- Cada pacote passa por um teste de captura num Windows de verdade.
