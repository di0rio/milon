<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="design/logo/svg/horizontal-on-dark.svg">
  <img src="design/logo/svg/horizontal-black.svg" alt="milon" width="280">
</picture>

**Um executor de testes rápido pra projetos com Vitest, que mora no terminal do seu editor.**

Motor em Rust · 1,2x a 4,6x mais rápido que o `vitest run` nos projetos medidos · os mesmos testes e a mesma config · roda de novo quando você salva · texto puro no CI

[npm](https://www.npmjs.com/package/milon-cli) · [Começo rápido](#começo-rápido) · [Um tour rápido](#um-tour-rápido) · [Como funciona](#como-funciona) · [No CI](#no-ci)

[English](README.md) · **Português (Brasil)**

<br>

<img src=".github/assets/milon-demo.webp" alt="Gravação do milon: 17 testes passam, uma mudança no carrinho quebra um, o Enter abre a falha com a linha do código e o diff, e depois da correção tudo passa de novo" width="100%">

</div>

<br>

O milon mostra os seus testes no painel de terminal do Cursor, do VS Code ou do Zed. Ele ocupa poucas linhas embaixo, coloca o que quebrou no topo da lista e abre o diff quando você aperta Enter.

Num terminal de 100 x 30 ou mais, ele ocupa a janela e mostra o resultado selecionado do lado da lista. O que estava lá volta quando você sai.

<img src=".github/assets/milon-full-screen.webp" alt="O milon num terminal grande: a lista na esquerda, e a falha do arquivo selecionado na direita, com a linha do código e o diff" width="100%">

O motor é escrito em Rust e tem os próprios `vi`, `expect`, mocks, snapshots e relatório de coverage, feitos pra dar o mesmo resultado que o Vitest 4.1 e o 5. Seus testes e sua config ficam como estão. Precisa do Node.js 22.15 ou mais novo e do Vite do seu projeto.

Projeto pessoal e open source (MIT, veja [LICENSE](LICENSE)). O milon não tem ligação com o time do Vitest.

> **Ainda no começo.** [Alguns projetos](#o-que-ainda-roda-no-vitest) ainda rodam no motor do próprio Vitest.

## Começo rápido

Num projeto que usa Vitest, sem instalar nada:

| | |
|---|---|
| npm | `npx milon-cli` |
| pnpm | `pnpm dlx milon-cli` |
| Bun | `bunx milon-cli` |

O pacote é `milon-cli` e o comando é `milon`.

Testou? [Conta como foi](https://github.com/di0rio/milon/discussions/71), mesmo se não funcionou.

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

Funciona no Linux (x64, ARM), no macOS (Apple silicon, Intel) e no Windows (x64, que também roda em ARM). Ele baixa só o binário do seu sistema, uns 5 MB, e você não precisa do Rust. O binário é um pacote opcional, então não instale com `--omit=optional`. O Node.js tem que estar instalado, mesmo com o Bun, porque os testes rodam nele.

## Como usar

```sh
milon                 # abre, e roda os testes afetados quando você salva
milon button          # só arquivos com "button" no caminho
milon -t 'adds two'   # só testes com esse nome
milon --bail 1        # para no primeiro teste que falhar
milon -u              # grava snapshots novos e alterados e sai
milon --coverage      # roda uma vez e mede coverage
milon a.test.ts:12    # só o teste daquela linha
milon --project unit  # só esse projeto da config
milon --inspect-brk   # um arquivo por vez, e espera o seu debugger
milon related src/cart.ts   # roda uma vez, só os testes que carregam o arquivo
milon --until-fail a.test.ts   # roda de novo e de novo até falhar
```

O `milon --help` mostra o resto: `--config`, `--exclude`, `--tags-filter`, `--max-workers`, `--test-timeout`, `--retry`, `--silent`, `--environment` e `--pass-with-no-tests`. Elas valem mais que a config. O `--root` roda o projeto de outra pasta.

Pra achar um teste que só falha às vezes, o `milon --until-fail a.test.ts` roda o arquivo até 100 vezes e para na primeira falha, com o erro e o que ele imprimiu. O `--until-fail=500` muda o limite. Um `retry` na config fica desligado enquanto isso, porque esconderia essa falha, mas um no próprio teste ainda vale. Os testes de tipos ficam de fora, e nenhum coverage é medido. Com `sequence.shuffle`, todas as rodadas têm a mesma ordem. Um teste que só falha com o computador ocupado pode nunca falhar sozinho: aí não passe o nome do arquivo, e todos rodam em cada vez.

Um script que chama o `vitest` também funciona com o `milon`, porque ele aceita `--run`, `--watch=false`, `--testNamePattern`, `--reporter`, `--outputFile` e `--coverage.*`. Ele também aceita flags que só mudam a config: `--globals`, `--pool`, `--dir`, `--mode`, `--hookTimeout`, `--maxConcurrency`, `--allowOnly`, `--sequence.shuffle`, `--typecheck`, `--no-isolate`, `--no-file-parallelism`, `--no-coverage` e `--no-color`.

Se o milon está só no projeto, coloque `npx`, `pnpm` ou `bunx` na frente: `npx milon-cli button`, `pnpm milon button`, `bunx milon-cli button`. O `npx` e o `bunx` procuram um pacote com o nome que você digita, então neles é `milon-cli`.

| Tecla | O que faz |
|---|---|
| digitar | filtra por arquivo ou nome do teste |
| `↑` `↓` | move |
| `Enter` | abre a falha: diff, código e lugar |
| `Tab` | roda aquele arquivo de novo |
| `/` | comandos: `all`, `failed`, `slow`, `output`, `update`, `stop`, `quit` |
| `Esc` | limpa ou volta |
| `Ctrl-C` | sai com código `130`, depois do teardown do `globalSetup`. Aperte de novo pra sair na hora |

O `/update` grava os snapshots dos arquivos que falharam. Ele não olha os arquivos que passaram, então, pra remover os snapshots que nenhum teste usa mais, rode `milon run -u`.

Um teste que nunca termina não trava o milon. O `/stop` troca o motor depois de 3 segundos e diz qual era o arquivo.

## No CI

No CI e em pipe, o milon roda uma vez e imprime texto puro. O `milon run` faz o mesmo em qualquer lugar, e o `--json` imprime um evento por linha. [Relatórios para outras ferramentas](docs/reports.md) (em inglês) descreve esse formato, e no que o relatório JUnit difere do Vitest.

No GitHub Actions, as falhas também aparecem do lado do código no pull request, e a página do job ganha um resumo. Como no Vitest, o resumo some quando o `reporters` não tem o `github-actions`, ou quando põe `jobSummary.enabled: false` nele.

Para a página de testes do seu CI, o `milon run --junit report.xml` grava um relatório JUnit. Sem a opção, ele vai pra onde a sua config diz: o `outputFile` do reporter `junit`, ou o `test.outputFile`. As outras opções desse reporter não são lidas.

O `milon run --changed` roda só os testes que carregam um arquivo sem commit, e o `--changed=origin/main` conta também os commits da sua branch. Roda tudo quando muda a config, um lockfile, um `package.json`, um `tsconfig`, um `.env` ou um arquivo do `forceRerunTriggers`. Com `--coverage`, o relatório tem só os arquivos que mudaram, como no Vitest. No CI, o checkout precisa do histórico: `fetch-depth: 0` no `actions/checkout`.

O `milon run --since-last-run` não precisa de git. Ele deixa de fora os arquivos que passaram e cujo código não mudou desde então, então a segunda rodada de um projeto todo verde não faz nada. Ele compara o próprio código, com a config, os pacotes e os snapshots, e não datas. Um teste que lê outros arquivos por conta própria, ou variáveis que a config não cita, tem que rodar sem a opção. Num CI, e com uma config que o milon não consegue acompanhar, todos os testes rodam e o milon avisa. Ele não mede coverage.

Para dividir uma execução entre máquinas, dê uma parte a cada uma: `milon run --shard 1/3`, `2/3` e `3/3`. Juntas, elas rodam cada arquivo uma vez. A divisão é igual à do Vitest, pelo nome dos arquivos e não pelo tempo que levam. O `--shard-times`, abaixo, muda isso.

Para ter um resultado só no final, guarde cada parte com `--save` e junte todas:

```sh
milon run --shard 1/3 --save parts --coverage   # em cada máquina, com a parte dela
milon merge parts --junit report.xml            # no final, com os arquivos de todas as partes
```

O `milon merge` mostra um resumo só, gera um relatório de coverage só e confere os limites de coverage. Ele falha quando algum teste falhou ou quando falta uma parte. Salvar uma parte de novo começa outra execução, e apaga as partes antigas daquela pasta.

Só junte partes em que você confia. Os caminhos dentro delas decidem quais arquivos o relatório de coverage mostra e onde ele grava. No CI, não junte partes do pull request de um desconhecido num job que tem segredos.

Quando alguns arquivos são bem mais lentos que os outros, uma máquina termina muito depois do resto. Divida pelo tempo:

```sh
milon merge parts --times test-times.json                        # grava quanto cada arquivo levou
milon run --shard 1/3 --shard-times test-times.json --save parts # da próxima execução em diante
```

Todas as máquinas precisam do mesmo arquivo, então faça commit dele. Com arquivos diferentes, algum teste não rodaria em lugar nenhum: o `milon merge` então falha e avisa. Grave de novo de vez em quando. Até lá, um arquivo novo conta como um comum.

A primeira rodada num projeto compila os pacotes. Guarde a pasta entre as execuções do CI, e as próximas pulam essa parte:

```yaml
- uses: actions/cache@v6
  with:
    path: ~/.cache/milon
    key: milon-${{ runner.os }}-${{ github.sha }}
    restore-keys: milon-${{ runner.os }}-
```

No macOS a pasta é `~/Library/Caches/milon`, e no Windows `~/AppData/Local/milon`. Num CI, o milon nunca guarda a config na pasta, porque ela pode ter segredos, e lê a config toda vez. Ele reconhece um CI pela variável `CI`, ou pelas do Azure Pipelines, TeamCity, Jenkins e AWS CodeBuild.

O `CI` conta com qualquer valor, até `CI=false`, como no Vitest: um snapshot que falta faz o teste falhar em vez de ser gravado. Pra desligar isso, não defina a variável.

| Código de saída | Significado |
|---|---|
| `0` | passou |
| `1` | algum teste falhou, a cobertura está abaixo do limite, ou um teardown falhou |
| `2` | não conseguiu rodar |
| `130` | interrompido, também com `Ctrl-C` na interface |

## Como funciona

<picture>
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/milon-how-it-works-light.svg">
  <img src=".github/assets/milon-how-it-works-dark.svg" alt="O milon é um binário em Rust que acha, compila e agenda os testes e mostra o resultado. Ele manda os arquivos pra processos Node.js quentes, que rodam tudo com o vi, o expect e os snapshots do próprio milon e devolvem o que passou e falhou." width="100%">
</picture>

O Rust acha os arquivos de teste, compila TypeScript e JSX, segue os imports, guarda o resultado em cache, decide o que roda onde e vigia as mudanças. O Node.js só executa o código compilado, em processos que ficam quentes. Cada arquivo de teste continua com os seus módulos, globais e página, então nada passa de um pro outro.

Alguns arquivos precisam dos plugins do seu projeto: `.vue`, `.svelte`, `?worker`, ou qualquer arquivo quando um plugin pode mudar ele. Quem compila esses é o seu próprio Vite, num processo separado, e o resto é com o Rust. Com Vue, Svelte e sufixos, o resultado vai pro cache. Com outros plugins, e com Svelte com opções na config, não, porque o milon não tem como saber o que eles leem, então esse processo abre em toda rodada.

Um teste que trava ou quebra derruba o processo dele, não a interface.

### Velocidade

| Projeto | milon | milon, primeira rodada | `vitest run` | `--no-isolate` | `--pool=vmThreads` |
|---|---|---|---|---|---|
| zustand (React, jsdom) | **0,55 s** | 1,15 s | 1,70 s | 1,76 s | falha |
| jotai (React, jsdom) | **1,48 s** | 2,11 s | 6,78 s | falha | 4,57 s |
| Svelte Testing Library (jsdom) | **2,12 s** | 2,48 s | 5,10 s | 4,31 s | 4,47 s |
| ufo (Node, type tests) | **0,64 s** | 0,85 s | 0,96 s | 0,97 s | 1,09 s |
| NestJS config (Node, plugins) | **10,28 s** | 10,35 s | 14,24 s | falha | falha |
| h3 (Node, type tests) | **3,55 s** | 3,96 s | 4,22 s | falha | falha |

Medianas de 5 rodadas alternadas da versão 0.4.0 no Linux, num computador com 16 threads. Um projeto em que um só arquivo ou o compilador de tipos leva quase todo o tempo ganha pouco, como o h3. A primeira rodada não tem cache, e é o que um CI sem cache guardado recebe.

Sem isolamento, os arquivos dividem o que os outros mudaram, então alguns projetos falham. Num projeto de arquivos pequenos que permite isso, o `--no-isolate` pode ser tão rápido quanto o milon.

Repita com `node compare/compare.mjs --time`. O mesmo script compara os resultados: de mais de 25.000 testes em 11 projetos open source, um deu diferente. Ele tem que terminar em 30 ms, e pode passar disso com todos os núcleos ocupados. Veja a [lista](docs/gaps.md#how-it-was-compared) (em inglês).

### O que ainda roda no Vitest

O milon passa pro motor do próprio Vitest, e diz o motivo, quando o projeto usa modo browser, benchmarks, `isolate: false`, um pool que não seja `forks` ou `threads`, um ambiente próprio, um `runner` ou um `sequence.sequencer` próprio, `watchTriggerPatterns` enquanto vigia, projetos com `ssr.resolve.conditions` diferentes, coverage com um provider que não seja o V8, ou um Vitest anterior ao 4.1. A [lista completa](docs/gaps.md#runs-in-vitests-own-engine) (em inglês) tem também opções mais raras. O `--engine vitest` força isso.

Testes de tipo (`typecheck.enabled`) também precisam do Vitest e do TypeScript, mas só eles rodam lá. Os outros testes ficam no motor do milon, e os dois resultados saem como um só.

Só essa parte precisa do pacote `vitest`. Sem ele, o milon ainda roda os outros projetos, pelas regras do Vitest 5. A [lista de diferenças](docs/gaps.md) diz o que mais falta.

Quando a config tem vários projetos e só alguns precisam disso, os outros continuam no motor do milon. Todos vão pro Vitest quando um precisa esperar o outro ou quando dividem algo: `groupOrder`, um limite em `maxWorkers`, ordem aleatória, um `globalSetup`, `--coverage`, `--shard`, `--bail` ou `--inspect-brk`.

Os reporters do Vitest não rodam no milon. O relatório JUnit é o próprio milon que grava, e ele diz o nome de qualquer outro reporter que a sua config ou o `--reporter` pede.

### O código

| Caminho | O que é |
|---|---|
| `crates/native` | O motor. `worker.mjs` é a parte que roda dentro do Node.js. |
| `crates/protocol` | As mensagens entre o milon e um motor de testes. Sem I/O. |
| `crates/core` | O estado da rodada a partir dos eventos, o processo do motor e o adaptador do Vitest. |
| `crates/tui` | A interface. `app.rs` é o estado, `view.rs` desenha, `theme.rs` tem todas as cores. |
| `crates/cli` | O comando `milon` e a saída em texto puro. |

## O nome

Mílon de Crotona foi um lutador da Grécia antiga. Dizem que ele carregou um bezerro todo dia até o bicho virar touro. O logo é esse touro em pé num disco, e os chifres, as pernas e a cabeça formam um M.

## Contribuir

```sh
npm ci --prefix fixtures
cargo run -- --root caminho/do/seu/projeto
```

Antes de commitar (o CI roda o mesmo):

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

O [AGENTS.md](AGENTS.md) mapeia o código, para pessoas e para agentes, e diz como sai uma versão. O [invariants.md](docs/invariants.md) lista as regras que uma mudança não pode quebrar, e como cada uma é conferida. Vulnerabilidades vão pelo caminho do [SECURITY.md](SECURITY.md), não por uma issue. Os três estão em inglês.

## Licença

MIT, veja [LICENSE](LICENSE).
