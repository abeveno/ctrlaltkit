<p align="center"><img src="assets/logo.png" width="420" alt="Ctrl-Alt-Kit"></p>

# Ctrl-Alt-Kit

[English](README.md) · [Tiếng Việt](README.vi.md) · [Bahasa Indonesia](README.id.md) · **Português** · [日本語](README.ja.md) · [한국어](README.ko.md) · [简体中文](README.zh-Hans.md) · [繁體中文](README.zh-Hant.md)

Converta, capture e grave a tela pelo menu do botão direito do Windows Explorer. Gratuito, de código aberto e escrito em Rust.

Tudo roda no seu computador. Nenhum arquivo é enviado, exceto pela ferramenta "Google Drive". O aplicativo só pergunta ao github.com, no máximo uma vez por dia, se há uma versão nova ([página de privacidade](PRIVACY.md), em inglês).

Desde a versão 0.21 há também um editor de texto e código, um desinstalador de aplicativos e uma VPN por OpenVPN, WireGuard e Surfshark.

![Ctrl-Alt-Kit](docs/images/command.gif)

| | |
|---|---|
| ![Veja quase qualquer arquivo](docs/images/viewer.png) | ![Gerencie arquivos em dois painéis](docs/images/files.png) |
| Veja quase qualquer arquivo | Gerencie arquivos em dois painéis |
| ![Todas as ferramentas em uma janela](docs/images/home.pt-BR.png) | ![Pastas que trabalham sozinhas](docs/images/watch.png) |
| Todas as ferramentas em uma janela | Pastas que trabalham sozinhas |

## Instalação

| Arquivo | Para |
|---|---|
| `CtrlAltKit-<versão>-setup.exe` | Usuário atual, sem direitos de administrador. Ativa o menu do botão direito |
| `CtrlAltKit-<versão>-portable.zip` | Descompacte e use. As configurações ficam na mesma pasta |

Baixe na [página de versões](https://github.com/abeveno/ctrlaltkit/releases). Precisa do Windows 10 ou 11 de 64 bits. Os arquivos ainda não têm assinatura digital, por isso o SmartScreen pode avisar.
O idioma segue o do Windows; mude em *Configurações > Aplicativo > Idioma*.

## Feito para quem fala português

- **Vozes de IA em português** ([Supertonic 3](https://huggingface.co/supertone-oss-archive/supertonic-3), 10 vozes, e [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M), 2 vozes) para audiolivros e dublagem. Valores como "R$ 45,00" e "12,5%" são lidos por extenso.
- **Transcrição e legendas em português** ([tinyasr](https://github.com/dkaraush/tinyasr), cerca de 35 MB).
- **Reconhecimento de texto (OCR) em português**, inclusive para tornar pesquisáveis os PDFs digitalizados.
- **Enviar no WhatsApp**: o arquivo é copiado e o WhatsApp abre; escolha a pessoa e pressione Ctrl+V.
- **A caixa de comando entende português**: digite *remover fundo*, *comprimir 200kb*, *legendas em inglês*.
- Só aparecem os modelos que servem para o seu idioma.

## O que dá para fazer

| Botão direito | Ferramentas |
|---|---|
| Imagens | Converter, remover o fundo\*, ampliar\*, apagar objetos\*, cortar em 1:1, 4:5, 9:16, 16:9, pôr logotipo, comprimir até um tamanho, copiar o texto (OCR), remover EXIF e GPS |
| Vídeo | Converter, extrair o som para MP3, legendas\*, traduzir legendas\*, dublar\*, separar a voz\*, cortar silêncios, passar para vertical, comprimir até um tamanho |
| Áudio | Converter, transcrever\*, reduzir ruído, normalizar o volume |
| PDF, Word | Juntar, dividir, comprimir, OCR, ler em voz alta, audiolivro\*, ortografia |
| Excel, CSV | Ver e editar CSV, juntar, remover linhas repetidas, dividir por coluna, gráfico rápido |
| Servidores | FTP e SFTP no gerenciador de arquivos, terminal SSH no estilo do PuTTY; contas guardadas com criptografia |
| Arquivos excluídos | Recuperar de unidades NTFS, FAT, exFAT e cartões de memória (Windows) |
| Compactados | Extrair ZIP, RAR, 7Z, TAR, ISO e outros, também com senha |
| Pastas | Achar arquivos duplicados, ver o que ocupa espaço, organizar |

Há também um visualizador para cerca de 340 tipos de arquivo, um gerenciador de arquivos com dois painéis, corte de vídeo sem recompressão, receitas (várias ferramentas em sequência) e pastas monitoradas.

## Modelos de IA

As ferramentas com \* usam modelos de IA que rodam no seu computador. Eles não vêm no instalador: baixe e apague em *Configurações > Componentes*.
A tradução usa [Hy-MT3](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF). Não use as vozes de IA para imitar alguém sem permissão.

## Caixa de comando

Selecione arquivos no Explorer, pressione `Ctrl + Alt + K` e digite o que você quer fazer. O atalho funciona enquanto a barra oculta estiver ativa.

## Teclado, computador acordado e renomear

- **Digitação** (*Configurações > Digitação*): digite acentos em um teclado americano (`n~ao` vira não, `voc^e` vira você) e use abreviações. Também há vietnamita, coreano, japonês e chinês; os dois últimos precisam baixar um dicionário.
- **Teclado** (*Configurações > Teclado*): mude o que uma tecla faz ou dê uma tarefa a um atalho: digitar um texto, abrir um programa ou site, executar um recurso do Ctrl-Alt-Kit. Dá para trazer o que você já tem no PowerToys.
- **Computador acordado** (*Configurações > Manter acordado*): o computador não entra em suspensão pelo tempo que você escolher.
- **Renomear vários arquivos**: clique com o botão direito, veja todos os nomes novos antes de mudar e desfaça se precisar.

## Capturar e gravar a tela

Uma barra oculta aparece quando o ponteiro toca a borda superior da tela. `PrtSc` captura a tela inteira, `Ctrl + PrtSc` uma região, `Ctrl + Alt + PrtSc` uma janela com rolagem e `Ctrl + Shift + PrtSc` grava a tela.

## Mais

A descrição completa, a linha de comando e como compilar estão no [README em inglês](README.md). O que mudou está no [changelog](CHANGELOG.md). A tradução fica em `crates/fc-model/lang/pt-BR.po`; correções são bem-vindas. Licença: GPL v3.
