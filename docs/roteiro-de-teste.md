# Roteiro de teste em aparelhos reais

Pacotes: página da execução **Pacotes** no GitHub Actions, em *Artifacts*. Pegue `windows` e `android`.

## PC (Windows), uns 10 minutos

1. Instale. Se o Defender avisar, **pare**, anote o nome da detecção e o arquivo afetado, e não libere nada.
2. **Configurações > Diagnóstico > Testar transmissão.** Leva até um minuto. Se alguma linha disser `CAIU`, achamos o culpado. Clique em **Copiar** e guarde o texto.
3. Crie uma sala, entre pelo celular e transmita o **monitor**. Mexa em janelas por um minuto.
4. Pare e transmita uma **janela**. Feche essa janela: o app deve avisar, e a conversa deve continuar.
5. Repita o passo 3 com o som do PC desligado.
6. Com a transmissão no ar, encerre só o processo dela pelo PowerShell. A transmissão deve parar com um aviso, e a conversa deve seguir:

```powershell
Get-CimInstance Win32_Process -Filter "CommandLine LIKE '%--transmissor%'" | Invoke-CimMethod -MethodName Terminate
```

## Celular (Android), uns 5 minutos

1. Instale por cima. O pacote de teste do CI usa a chave do projeto; se o Android recusar, desinstale antes.
2. Entre na sala, fale, assista à tela do PC.
3. Transmita a tela do celular e pare.

## O que mandar

O texto do passo 2, o que apareceu na tela em cada passo que falhou e, se o app fechou, o relatório que ele mostra ao reabrir.
