# Contribuindo

## Onde fica cada coisa

| Pasta | O que tem |
|---|---|
| `app/ui/` | **O visual.** Um arquivo por tela, em [Slint](https://docs.slint.dev), parecido com CSS e HTML juntos |
| `app/src/` | Liga os botões da tela ao resto (`control.rs`) e mostra o vídeo (`view.rs`) |
| `core/` | Salas, voz (`core/src/voice`), vídeo, convites e atualização. Não sabe nada de tela |
| `docs/` | Desenho, plano, pesquisa e o que fazer com quedas e antivírus |
| `android/` | A parte em Kotlin que o Android exige |
| `packaging/`, `tools/` | Instalador e scripts |
| `site/` | A página que abre quando alguém clica num convite |

## Mudar o visual

Cores, medidas e duração das animações estão em `app/ui/theme.slint`: mude ali e o app todo acompanha. As telas:

`home.slint` início e boas-vindas · `room.slint` sala · `callbar.slint` barra da chamada fora da sala · `settings.slint` configurações · `sound.slint` ajustes de som · `dialogs.slint` janelas de criar, convidar, transmitir e atualizar · `widgets.slint` botões e campos

Para ver a mudança na hora, sem compilar nada, instale a extensão **Slint** no VS Code, abra `app/ui/app.slint` e clique em *Show Preview*. Também dá para colar um componente em <https://slintpad.com>.

Os ícones são SVG de 24×24 em `app/ui/icons`.

## Mandar uma mudança

```sh
git switch -c minha-mudanca
git commit -am "Muda a cor do botão de sair"
git push -u origin minha-mudanca
```

Depois abra um *Pull request* no GitHub. Os testes rodam sozinhos.

## Rodar no computador

Precisa de Linux ou WSL com [Rust](https://rustup.rs). A primeira vez demora, porque compila o FFmpeg.

```sh
sudo apt install nasm cmake pkg-config libasound2-dev libfontconfig-dev
tools/build-ffmpeg.sh linux
cargo run
cargo test
```

No Linux o app abre e conversa, mas transmite só uma imagem de teste. Para abrir dois ao mesmo tempo e conversar entre eles:

```sh
NEXUS_DIR=/tmp/a cargo run
NEXUS_DIR=/tmp/b cargo run -- "LINK-DO-CONVITE"
```

No Windows, a tela é capturada por um segundo processo do próprio app (`core/src/sender.rs`), para um driver ruim não derrubar a conversa.

Os instaladores saem de `tools/pacote.sh windows` e `tools/pacote.sh android`.

## Lançar uma versão

1. Mude `version` no `Cargo.toml` da raiz, rode `cargo check` e escreva as novidades em `NOTAS.md`.
2. No GitHub: **Actions → Lançar versão → Run workflow**.

Quem já tem o app recebe o aviso. Só funciona com estes segredos em *Settings → Secrets and variables → Actions*:

| Segredo | O que é |
|---|---|
| `NEXUS_SIGN_KEY` | Assina as atualizações. O app recusa o que não tiver esta assinatura |
| `NEXUS_KEYSTORE_B64` | Chave do Android, em base64 |
| `NEXUS_KEYSTORE_PASSWORD` | Senha dela |

A pessoa dona do projeto cadastra os três de uma vez, no PowerShell, com o `chaves-nexus.txt` em Downloads:

```powershell
irm https://raw.githubusercontent.com/EliaxZen/nexus/main/tools/configurar.ps1 | iex
```

**Guarde uma cópia das chaves fora do GitHub.** Sem elas, quem já instalou nunca mais recebe atualização.
