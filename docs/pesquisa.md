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
| [Fluent Emoji](https://github.com/microsoft/fluentui-emoji) | MIT | **Sim, como imagem,** nas oito reações. SVG de poucos KB |
| [Noto Emoji](https://github.com/googlefonts/noto-emoji) | Em dúvida: o README diz Apache-2.0, o `LICENSE` da raiz virou OFL-1.1 em 2024 | Não, até isso ficar claro |
| [Twemoji](https://github.com/jdecked/twemoji) | Imagens CC BY 4.0 | Não: pede crédito visível |
| [OpenMoji](https://github.com/hfg-gmuend/openmoji) | CC BY-SA 4.0 | Não: arte adaptada herda a licença |

O app desenha com FemtoVG no Windows e Skia no Android. Os dois têm caminho para letras coloridas, mas o resultado depende da fonte de cada sistema. Com imagens, o emoji é igual nos dois aparelhos. No Windows, a letra colorida foi conferida nos dois modos de desenho e serve ao chat; no Android falta ver num aparelho.

## Sons das reações

| Opção | Licença | Decisão |
|---|---|---|
| Gerados pelo próprio app, como os avisos | A do app | **Sim.** Nenhum arquivo, nenhuma licença para acompanhar |
| [Kenney Interface Sounds](https://kenney.nl/assets/interface-sounds) | CC0 | Se os gerados não agradarem |
| [Freesound](https://freesound.org), filtrando por CC0 | CC0, arquivo por arquivo | Idem |

Os sons tocam pelo mesmo misturador dos avisos, que já é a referência do cancelamento de eco.

## Foto do perfil

| Opção | Licença | Windows / Android | Decisão |
|---|---|---|---|
| [`image`](https://github.com/image-rs/image) só com JPEG, PNG e WebP | MIT/Apache-2.0 | Sim / Sim | **Sim.** Em Rust, com limite de tamanho e de memória ao abrir. O Slint já a trazia |
| Janela de abrir arquivo do próprio Windows | Do sistema | Só Windows | **Sim.** Nenhuma biblioteca a mais |
| [`rfd`](https://github.com/PolyMeilex/rfd) | MIT | Sim / Não | Não: não cobre o Android, e uma função do sistema resolve no Windows |
| Seletor do próprio Android | Do sistema | Só Android | **Sim.** Não pede permissão para ver a galeria. O Android decodifica, então HEIC também serve |

## Login e sincronização

| Opção | Custo | Exige | Windows / Android | Decisão |
|---|---|---|---|---|
| [`drive.appdata`](https://developers.google.com/workspace/drive/api/guides/appdata) no Drive da própria pessoa | Grátis dentro das cotas | Só a [verificação básica](https://developers.google.com/workspace/drive/api/guides/api-specific-auth): o escopo não é sensível | Sim / Sim | **Sim.** Sem servidor nem banco nosso; os dados ficam com a pessoa. Passo a passo em [google.md](google.md) |
| [Supabase](https://supabase.com/pricing) | Grátis: 50 mil usuários, 500 MB | Servidor de terceiros; **pausa após 1 semana sem uso** | Sim / Sim | Não |
| [Firebase](https://firebase.google.com/pricing) | Plano Spark grátis, com limites | Projeto e regras de segurança nossos | Android sim; no Windows só pela API web | Não |

- **Windows:** [navegador do sistema, PKCE e retorno em `127.0.0.1`](https://developers.google.com/identity/protocols/oauth2/native-app).
- **Android:** o Credential Manager faz só o login; para usar o Drive, o Google recomenda o [`AuthorizationClient`](https://developer.android.com/identity/authorization). Os dois precisam da biblioteca `play-services-auth`, que sai sob a [licença do SDK do Android](https://developer.android.com/studio/terms.html) (conferida no arquivo do Maven) e não é livre: não combina com um app GPL. **Decisão:** o [`AccountManager`](https://developer.android.com/reference/android/accounts/AccountManager) do próprio sistema, sem biblioteca. O formato `oauth2:` que ele usa com contas Google não está na documentação atual, então falta provar num celular de verdade.
- **Cobrança:** o Google anunciou [cobrança do Drive a partir de abril de 2027](https://developers.google.com/workspace/drive/api/guides/quotas) para projetos no "Scaled Tier" ligados a uma conta de faturamento. O projeto não deve entrar nele.

## Animações

`animate`, `states` e `transitions` do [Slint](https://docs.slint.dev), que já está no app. Nenhuma biblioteca nova.
