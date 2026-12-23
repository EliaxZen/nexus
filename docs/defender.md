# O Defender e o NEXUS

## O que já se sabe

O aviso foi `Trojan:Win32/Bearfoos.A!ml`. O final `!ml` indica que um modelo estatístico achou o arquivo parecido com outros, sem reconhecer uma ameaça conhecida. Isso é sujeito a erro, mas **não prova** que seja engano. O que conferimos:

| Pergunta | Resposta |
|---|---|
| O instalador publicado saiu do nosso CI? | **Sim.** O da página de versões é idêntico, byte a byte, ao do GitHub Actions |
| As partes em C eram conferidas? | **Não.** x264, AMF, NVENC e mingw vinham da versão do dia. Agora têm commit fixo, e o FFmpeg tem SHA-256 conferido |
| E as em Rust? | O `Cargo.lock` fixa cada uma por SHA-256. O CI passou a procurar falhas conhecidas nelas |

SHA-256 dos arquivos publicados:

| Versão | Instalador `NEXUS-Windows.exe` | Programa `nexus.exe` |
|---|---|---|
| 0.1.0 | `2cd4a065e3180b28e1447b928b7d273cdfeb0c15ec01354952c90885d5effff8` | `ac3c208c4b29d67ffaadeded2c2485d80ee5c0ed56c9cb63d563a89a3e982282` |
| 0.2.0 | `897aa2f6cc66f84f389cf702b4d34bd04502bd0d3555c193042491164ed4aabe` | `c2bce2d471c49d625d8788e79be7725b0d40a98f8941b27bf7ae9d17d40121c5` |

Falta saber se o arquivo no computador afetado é um desses. Compare no PowerShell:

```powershell
Get-FileHash "$env:LOCALAPPDATA\Programs\NEXUS\nexus.exe", "$env:USERPROFILE\Downloads\NEXUS-Windows.exe"
```

Se algum não bater com a tabela, não abra o arquivo e avise.

No computador afetado, o Defender acusou só o instalador da 0.1.0, 7 segundos **depois** da queda. Ou seja: não foi ele que fechou o app.

### O que o Defender diz hoje

Em 23/12/2026, com as assinaturas 1.467.141.0, a verificação sob demanda num Windows Server 2025 não encontrou ameaça no pacote novo nem nos instaladores da 0.1.0 e da 0.2.0. Ela **não** é igual à do seu PC: lá a proteção em tempo real também consulta a nuvem e observa o que o programa faz ao rodar, e é daí que costuma vir um `!ml`.

## O que o projeto faz

- Dados de versão completos e manifesto no `.exe`, sem pedir administrador.
- Ferramentas com versão fixa, sem caminhos nem datas no arquivo. Duas montagens saem **quase** iguais: a ordem da lista de DLLs ainda varia com o ligador do Rust, e com ela o SHA-256. Por isso a prova de origem é o atestado, não refazer a montagem.
- A cada versão, `SHA256SUMS.txt` e um atestado público de origem: `gh attestation verify NEXUS-Windows.exe -R EliaxZen/nexus`.
- O CI instala o pacote num Windows de verdade e passa o Defender nele antes de alguém baixar.

Não usamos ofuscação nem criamos exclusões, e não pedimos a ninguém para desligar o antivírus.

## Avisar a Microsoft

1. Abra <https://www.microsoft.com/en-us/wdsi/filesubmission> e escolha **Software developer**.
2. Envie o `NEXUS-Windows.exe` e, se foi ele o acusado, o `nexus.exe`.
3. Marque **Incorrectly detected as malware/malicious** e escreva o nome exato da detecção e a versão das definições.
4. Em informações, cole o endereço do repositório, o SHA-256 e o link da execução do CI.
5. Guarde o número do envio. Cada versão nova é um arquivo novo, e pode ser preciso repetir.

## Assinatura grátis pela SignPath Foundation

O certificado é da fundação, e ela aparece como editora. As [condições](https://signpath.org/terms) contra o que temos hoje:

| Condição | Situação |
|---|---|
| Código aberto, publicado e mantido | Sim, mas o projeto é muito novo e pode ser recusado por isso |
| Licença OSI "sem licenciamento comercial duplo para todos os componentes" | **Dúvida.** Slint e x264 também são vendidos com licença comercial. Pergunte antes de contar com isso |
| Nada proprietário, fora bibliotecas do sistema | Sim. Os cabeçalhos da NVIDIA e da AMD são MIT |
| Verificação em duas etapas no GitHub e na SignPath | A confirmar com o dono |
| Página com "Code signing policy", papéis e privacidade | Falta; fazer junto com o pedido |
| Desinstalador e aviso de mudanças no sistema | Sim |

Quem se candidata é o dono do repositório, em <https://signpath.org/apply>. Assinatura ajuda, mas a reputação de um arquivo novo ainda leva tempo.
