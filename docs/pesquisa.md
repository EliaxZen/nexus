# Pesquisa: opções comparadas para cada parte

Licenças e limites conferidos na fonte em 23/12/2026. "Sim" em Windows e Android quer dizer que há suporte documentado; o que já foi testado aqui está dito. Captura de quedas e envio de relatórios estão em [diagnostico.md](diagnostico.md).

## Falha ao transmitir

| Opção | Licença e custo | Windows / Android | Decisão |
|---|---|---|---|
| Captura e codificação num processo à parte | Código nosso | Windows (no Android o sistema já codifica fora do nosso código) | **Sim.** Uma queda em qualquer momento não derruba a chamada |
| Só testar o codificador à parte e depois abrir no app | Código nosso | Windows | Não: não protege do driver que cai no meio, e abre tudo duas vezes |
| [SignPath Foundation](https://signpath.org/terms) | Grátis | Windows | **Candidatar-se**, com uma dúvida a tirar antes: veja [defender.md](defender.md) |

## Chat e protocolo

| Opção | Licença | Windows / Android | Decisão |
|---|---|---|---|
| Fluxos QUIC da conexão que já existe | iroh, MIT/Apache-2.0 | Sim / Sim | **Sim.** Sem servidor e já cifrado de ponta a ponta |
| [iroh-gossip](https://github.com/n0-computer/iroh-gossip) | MIT/Apache-2.0 | Sim / Sim | Não: serve a grupos grandes; aqui todos já estão ligados a todos |

## Emojis

| Opção | Licença | Decisão |
|---|---|---|
| [Noto Emoji](https://github.com/googlefonts/noto-emoji) | Imagens Apache-2.0; fontes OFL-1.1 | **Sim, como imagem.** Compatível com a GPLv3 e completo |
| [Fluent Emoji](https://github.com/microsoft/fluentui-emoji) | MIT | Segunda opção |
| [Twemoji](https://github.com/jdecked/twemoji) | Imagens CC BY 4.0 | Não: pede crédito visível |
| [OpenMoji](https://github.com/hfg-gmuend/openmoji) | CC BY-SA 4.0 | Não: arte adaptada herda a licença |

O app desenha com FemtoVG no Windows e Skia no Android. Os dois têm caminho para letras coloridas, mas o resultado depende da fonte de cada sistema. Com imagens, o emoji é igual nos dois aparelhos. A prova na tela fica para a etapa 5.

## Sons das reações

| Opção | Licença | Decisão |
|---|---|---|
| [Kenney Interface Sounds](https://kenney.nl/assets/interface-sounds) | CC0 | **Sim** |
| [Freesound](https://freesound.org), filtrando por CC0 | CC0, arquivo por arquivo | Complemento |

Os sons tocam pelo mesmo misturador dos avisos, que já é a referência do cancelamento de eco.

## Login e sincronização

| Opção | Custo | Exige | Windows / Android | Decisão |
|---|---|---|---|---|
| [`drive.appdata`](https://developers.google.com/workspace/drive/api/guides/appdata) no Drive da própria pessoa | Grátis dentro das cotas | Só a [verificação básica](https://developers.google.com/workspace/drive/api/guides/api-specific-auth): o escopo não é sensível | Sim / Sim | **Sim.** Sem servidor nem banco nosso |
| [Supabase](https://supabase.com/pricing) | Grátis: 50 mil usuários, 500 MB | Servidor de terceiros; **pausa após 1 semana sem uso** | Sim / Sim | Não |
| [Firebase](https://firebase.google.com/pricing) | Plano Spark grátis, com limites | Projeto e regras de segurança nossos | Android sim; no Windows só pela API web | Não |

- **Windows:** [navegador do sistema, PKCE e retorno em `127.0.0.1`](https://developers.google.com/identity/protocols/oauth2/native-app).
- **Android:** o Credential Manager faz o login; para usar o Drive, o Google recomenda o [`AuthorizationClient`](https://developer.android.com/identity/authorization). Ele depende do Google Play Services, que não é aberto: o app precisa funcionar igual sem ele.
- **Cobrança:** o Google anunciou [cobrança do Drive a partir de abril de 2027](https://developers.google.com/workspace/drive/api/guides/quotas) para projetos no "Scaled Tier" ligados a uma conta de faturamento. O projeto não deve entrar nele.

## Animações

`animate`, `states` e `transitions` do [Slint](https://docs.slint.dev), que já está no app. Nenhuma biblioteca nova.
