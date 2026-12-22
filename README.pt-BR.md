<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="design/logo/svg/horizontal-on-dark.svg">
  <img src="design/logo/svg/horizontal-black.svg" alt="milon" width="280">
</picture>

**Uma interface de testes pra JavaScript e TypeScript que mora no terminal do seu editor.**

Rust e Ratatui · roda o Vitest que você já tem · nada pra configurar · roda de novo quando você salva · texto puro no CI

[npm](https://www.npmjs.com/package/milon-cli) · [Começo rápido](#começo-rápido) · [Um tour rápido](#um-tour-rápido) · [Como funciona](#como-funciona) · [No CI](#no-ci)

[English](README.md) · **Português (Brasil)**

<br>

<img src=".github/assets/milon-demo.webp" alt="Gravação do milon: 17 testes passam, uma mudança no carrinho quebra um, o Enter abre a falha com a linha do código e o diff, e depois da correção tudo passa de novo" width="100%">

</div>

<br>

O milon mostra os seus testes no painel de terminal do Cursor, do VS Code ou do Zed. Ele ocupa poucas linhas embaixo, coloca o que quebrou no topo da lista e abre o diff quando você aperta Enter.

Ele usa o Vitest instalado no seu projeto, então sua config, seus plugins e seus mocks continuam funcionando. Precisa do Vitest 3 ou mais novo e do Node.js 20 ou mais novo.

Projeto pessoal e open source (MIT, veja [LICENSE](LICENSE)). O milon não tem ligação com o time do Vitest.

> **Ainda no começo.** Coverage ainda não funciona: o milon desliga e avisa.

## Começo rápido

Num projeto que usa Vitest, sem instalar nada:

| | |
|---|---|
| npm | `npx milon-cli` |
| pnpm | `pnpm dlx milon-cli` |
| Bun | `bunx milon-cli` |

O pacote é `milon-cli` e o comando é `milon`.

## Um tour rápido

<table>
<tr>
<td width="50%"><img src=".github/assets/milon-failure.webp" alt="Um teste que falhou, com o erro, a linha do código e o diff entre 90 e 99.9"></td>
<td width="50%"><img src=".github/assets/milon-filter.webp" alt="A lista filtrada pelas letras c, o, u"></td>
</tr>
<tr>
<td><b>A falha numa tela só.</b> O Enter mostra o erro, a linha que falhou e o diff. O Esc volta pra mesma linha da lista.</td>
<td><b>Digite pra filtrar.</b> Por arquivo ou por nome do teste. O Tab roda de novo o arquivo selecionado.</td>
</tr>
<tr>
<td width="50%"><img src=".github/assets/milon-slow.webp" alt="O tempo dividido em ambiente, setup, import e testes, e depois os arquivos mais lentos"></td>
<td width="50%"><img src=".github/assets/milon-commands.webp" alt="A lista de comandos que abre quando você digita uma barra"></td>
</tr>
<tr>
<td><b>Pra onde vai o tempo.</b> O <code>/slow</code> divide em ambiente, setup, import e testes, e lista os arquivos mais lentos.</td>
<td><b>Comandos no <code>/</code>.</b> Rodar tudo, só o que falhou, atualizar snapshots ou parar.</td>
</tr>
</table>

<sub>Capturas reais do milon 0.1.0 num projeto pequeno de exemplo, desenhadas a partir da saída do terminal.</sub>

## Instalação

No projeto:

| | |
|---|---|
| npm | `npm install -D milon-cli` |
| pnpm | `pnpm add -D milon-cli` |
| Bun | `bun add -d milon-cli` |

Use como script de teste. Ele abre no seu terminal e roda uma vez só no CI:

```json
{
  "scripts": {
    "test": "milon"
  }
}
```

Ou instale pra todos os projetos:

| | |
|---|---|
| npm | `npm install -g milon-cli` |
| pnpm | `pnpm add -g milon-cli` |
| Bun | `bun add -g milon-cli` |

Funciona no Linux (x64, ARM), no macOS (Apple silicon, Intel) e no Windows (x64). O binário certo já vem no pacote, então você não precisa do Rust. O Node.js tem que estar instalado, mesmo com o Bun, porque o Vitest roda nele.

## Como usar

```sh
milon                 # abre, e roda os testes afetados quando você salva
milon button          # só arquivos com "button" no caminho
milon -t 'adds two'   # só testes com esse nome
```

Se o milon está só no projeto, coloque `npx`, `pnpm` ou `bunx` na frente: `npx milon button`, `pnpm milon button`, `bunx milon button`.

| Tecla | O que faz |
|---|---|
| digitar | filtra por arquivo ou nome do teste |
| `↑` `↓` | move |
| `Enter` | abre a falha: diff, código e lugar |
| `Tab` | roda aquele arquivo de novo |
| `/` | comandos: `all`, `failed`, `slow`, `output`, `update`, `stop`, `quit` |
| `Esc` | limpa ou volta |
| `Ctrl-C` | sai |

Um teste que nunca termina não trava o milon. O `/stop` troca o motor depois de 3 segundos e diz qual era o arquivo.

## No CI

No CI e em pipe, o milon roda uma vez e imprime texto puro. O `milon run` faz o mesmo em qualquer lugar, e o `--json` imprime um evento por linha.

| Código de saída | Significado |
|---|---|
| `0` | passou |
| `1` | teste falhou |
| `2` | não conseguiu rodar |
| `130` | interrompido |

## Como funciona

<picture>
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/milon-how-it-works-light.svg">
  <img src=".github/assets/milon-how-it-works-dark.svg" alt="O milon é um binário em Rust com a interface. Ele abre o Vitest do seu projeto num processo Node.js separado, manda rodar, parar e atualizar, e lê de volta o que começou, passou e falhou, um JSON por linha." width="100%">
</picture>

O Vitest roda num processo separado e conversa com o milon por um protocolo de linhas. Um teste que trava ou quebra derruba esse processo, não a interface, e outro motor pode entrar no lugar do Vitest depois sem mexer na tela.

Os testes rodam na velocidade do próprio Vitest. Comparado com o `vitest run` em 10 pacotes reais, o milon deu o mesmo resultado nos 176 arquivos e 2.267 testes.

| Caminho | O que é |
|---|---|
| `crates/protocol` | As mensagens entre o milon e um motor de testes. Sem I/O. |
| `crates/core` | O estado da rodada a partir dos eventos, o processo do motor e o adaptador do Vitest. |
| `crates/tui` | A interface. `app.rs` é o estado, `view.rs` desenha, `theme.rs` tem todas as cores. |
| `crates/cli` | O comando `milon` e a saída em texto puro. |

## O nome

Mílon de Crotona foi um lutador da Grécia antiga. Dizem que ele carregou um bezerro todo dia até o bicho virar touro. O logo é esse touro em pé num disco, e os chifres, as pernas e a cabeça formam um M.

## Rodar do código

```sh
npm ci --prefix fixtures
cargo run -- --root caminho/do/seu/projeto
```

Antes de commitar (o CI roda o mesmo):

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

## Licença

MIT, veja [LICENSE](LICENSE).
