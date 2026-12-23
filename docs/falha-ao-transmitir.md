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

Confirmado pelo dono do projeto em 23/12/2026, num Windows 11 com RTX 5070 (driver 32.0.16.2147): as quedas das duas versões têm estes deslocamentos, e com a correção NVENC e x264 transmitem em 1440p. O Media Foundation não abre nessa placa, e o FFmpeg oficial dá o mesmo erro; o app passa ao codificador seguinte.

## E o Defender?

Esta falha explica o fechamento sem o Defender. O aviso dele pode ter vindo do arquivo, que é novo e sem assinatura, ou da própria queda. São coisas separadas: veja [defender.md](defender.md).

## O que mudou

- Da versão 14 só entram os cabeçalhos da captura. Os da biblioteca C são os do sistema, iguais aos da biblioteca ligada.
- A montagem do FFmpeg para se a função trocada aparecer de novo.
- A captura roda num processo separado: outra falha assim não derruba a conversa.
- Cada pacote passa por um teste de captura num Windows de verdade.
