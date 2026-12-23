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

### Novidades da 0.3.0

1. **Voltar:** numa chamada, use o botão ou o gesto de voltar do Android. O app deve ir para o início sem sair da chamada, e a barra de baixo leva de volta à sala.
2. **Chat:** abra, escreva com emojis e mande um link. O teclado não pode cobrir o campo. Toque no link: abre o navegador.
3. **Reações:** mande três. O som deve sair uma vez só no outro aparelho, sem eco.
4. **Foto:** em Configurações > Perfil, escolha uma foto tirada com o celular deitado, de preferência em HEIC. Ela deve aparecer em pé. Arraste, aproxime e use. O PC deve mostrar a foto nova em poucos segundos.

## Novidades no PC, uns 5 minutos

1. **Som das reações:** ouça as oito. Volume e gosto são com você.
2. **Recorte:** ao escolher a foto, arraste com o mouse. A borda da imagem nunca pode entrar no quadro.
3. **Aviso de mensagem:** deixe o NEXUS atrás de outra janela e peça para alguém escrever no chat. O ícone deve piscar na barra de tarefas.
4. **Eco:** sem fone, com o som alto, transmita a tela com um vídeo tocando. Quem está do outro lado não pode ouvir a própria voz.

## Placas de vídeo

Repita o teste de transmissão num PC com placa **AMD** e num com **Intel**. A NVIDIA (RTX 5070) já passou.

## Versões misturadas

Com a 0.2.0 já foi testado. Falta uma pessoa com a **0.1.0** de verdade na mesma sala: voz e tela devem seguir normais, e o chat deve avisar que ela não vê as mensagens.

## Atualização e antivírus

1. Num PC com a 0.2.0 instalada, aceite a atualização. Salas, nome e volumes devem continuar.
2. Em outro PC, baixe o instalador **pelo navegador** e abra. Se o Defender avisar, pare e anote.

## Conta Google

Só depois dos passos de [google.md](google.md).

1. **PC:** entre, autorize no navegador e volte. Deve aparecer seu e-mail e "Sincronizado".
2. **Celular:** entre com a mesma conta. Nome, foto e tema do PC devem chegar. Este é o ponto com mais dúvida: anote qualquer mensagem de erro.
3. Mude o status num aparelho, espere um minuto e toque em **Sincronizar** no outro.
4. Ligue as salas recentes nos dois; depois desligue num deles.
5. Toque em **Apagar da conta** num aparelho e em **Sincronizar** no outro: ele deve sair da conta sem perder nada local.
6. Espere mais de 7 dias e abra de novo: deve continuar conectado. Se pedir login, o app ficou em "Teste" no Google Cloud.

## O que mandar

O texto do passo 2, o que apareceu na tela em cada passo que falhou e, se o app fechou, o relatório que ele mostra ao reabrir.
