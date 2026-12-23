# Login com Google: como ligar

O login é opcional e serve só para levar perfil e preferências de um aparelho para outro. Sem os passos abaixo o app compila e funciona igual; a seção "Conta Google" simplesmente não aparece.

É grátis. **Não** ligue uma conta de faturamento ao projeto.

## 1. Criar o projeto

1. Abra [console.cloud.google.com](https://console.cloud.google.com/projectcreate) e crie um projeto chamado `NEXUS`.
2. Em [APIs e serviços > Biblioteca](https://console.cloud.google.com/apis/library/drive.googleapis.com), ative a **Google Drive API**.

## 2. Tela de consentimento

Em [Google Auth Platform](https://console.cloud.google.com/auth/overview):

1. **Branding:** nome `NEXUS`, seu e-mail de suporte, página inicial `https://eliaxzen.github.io/nexus/` e política de privacidade `https://eliaxzen.github.io/nexus/privacidade.html` (ela só abre depois que esta etapa chegar à `main`). Não envie logotipo: ele exige verificação da marca.
2. **Público-alvo (Audience):** escolha **Externo** e depois clique em **Publicar app**. Em "Teste", só entram 100 pessoas cadastradas à mão e o login vence a cada 7 dias.
3. **Acesso a dados (Data access):** adicione só `https://www.googleapis.com/auth/drive.appdata`. Ele aparece como **não sensível**, por isso a [verificação do app não é obrigatória](https://support.google.com/cloud/answer/13463073). Sem a verificação da marca, a tela do Google pode não mostrar o nome do app.

## 3. Criar os dois clientes

Em [Clientes](https://console.cloud.google.com/auth/clients) > **Criar cliente**:

| Tipo | Preencher |
|---|---|
| **App para computador** | Nome `NEXUS Windows`. Copie o ID e a chave secreta na hora: ela só aparece uma vez |
| **Android** | Nome do pacote `dev.eliaxzen.nexus` e a impressão SHA-1 abaixo |

SHA-1 do certificado que assina o APK lançado (lida do APK público da 0.2.0):

```
CF:A5:13:AD:56:DC:B1:5C:4E:26:E8:23:66:62:61:59:B7:AE:84:99
```

O cliente do Android não vai no código: o Google reconhece o app pelo pacote e pela assinatura. Um APK compilado por você, com outra assinatura, não consegue fazer login.

## 4. Guardar no GitHub

Em Settings > Secrets and variables > Actions:

- **Variables:** `NEXUS_GOOGLE_ID` com o ID do cliente de computador (termina em `.apps.googleusercontent.com`);
- **Secrets:** `NEXUS_GOOGLE_SECRET` com a chave secreta dele.

Falta também entregar os dois ao pacote. Em `.github/workflows/pacotes.yml`, logo abaixo da linha `permissions`:

```yaml
env:
  NEXUS_GOOGLE_ID: ${{ vars.NEXUS_GOOGLE_ID }}
  NEXUS_GOOGLE_SECRET: ${{ secrets.NEXUS_GOOGLE_SECRET }}
```

Com isso, todo pacote sai com o login. Não coloque nenhum dos dois no código.

**A chave secreta vai dentro do programa e dá para extrair.** O Google [trata apps de computador como públicos](https://developers.google.com/identity/protocols/oauth2/native-app) e diz que ela não protege nada; quem protege é o PKCE. Ela não dá acesso aos dados de ninguém nem à sua conta. A documentação a lista como opcional; se o login funcionar sem ela, dá para apagar o segredo.

## Como funciona

- **Windows:** o app abre o navegador do sistema e espera a volta em `127.0.0.1`, numa porta sorteada, com PKCE e `state`. O acesso fica no Gerenciador de Credenciais do Windows.
- **Android:** o app usa as contas que já estão no aparelho, pelo `AccountManager` do próprio sistema. O acesso fica com o Android.
- **Conflito:** num aparelho novo vale o que já está na conta. Depois, vale quem mudou; se os dois mudaram, vale o aparelho que sincronizar por último.
- **Sair** desliga só aquele aparelho. O app não revoga a permissão, porque isso [derrubaria todos os outros](https://developers.google.com/identity/protocols/oauth2/native-app).
- **Testar sem conta:** numa compilação de desenvolvimento, `NEXUS_GOOGLE_TEST=http://127.0.0.1:PORTA` troca o Google por um servidor local. O app lançado ignora essa variável.
