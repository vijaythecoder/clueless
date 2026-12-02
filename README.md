# Clueless

[![License: AGPL-3.0](https://img.shields.io/badge/License-AGPL--3.0-blue)](LICENSE)

AI-powered meeting assistant for real-time transcription, conversation analysis, and actionable insights.

![Clueless Demo](https://raw.githubusercontent.com/vijaythecoder/clueless/main/public/images/clueless.gif)

## Download

### 🖥️ Ready to use? Download the desktop app!

[![Download for macOS](https://img.shields.io/badge/Download%20for%20macOS-DMG-blue?logo=apple&logoColor=white)](https://github.com/vijaythecoder/clueless/releases)

**Requirements for running the app:**
- macOS 10.15 or later
- OpenAI API key (add it in the app settings)

No development tools needed - just download, install, and start transcribing!

## Features

- **Real-time Transcription**: Capture and transcribe conversations as they happen
- **Intelligent Analysis**: AI-powered analysis of meeting content to surface key points and themes
- **Action Item Extraction**: Automatically identify and extract action items from conversations
- **Conversation Storage**: Store and organize all your meetings and conversations for future reference
- **Insights Generation**: Get AI-generated summaries and insights from your meetings
- **Context Preservation**: Maintain conversation context across multiple sessions
- **Desktop Integration**: Native desktop app for seamless meeting assistance

## Community

Join our growing community of contributors and users!

[![Discord](https://img.shields.io/discord/1392929316559519864?color=7289DA&label=Discord&logo=discord&logoColor=white)](https://discord.gg/PhPMPrxcKw)

- 💬 [Discord Community](https://discord.gg/PhPMPrxcKw) - Chat with other users and contributors
- 🐛 [Issue Tracker](https://github.com/vijaythecoder/clueless/issues) - Report bugs or request features
- 💡 [Discussions](https://github.com/vijaythecoder/clueless/discussions) - Share ideas and get help

## Development Setup

> **Just want to use the app?** Check the [Download](#download) section above!

For developers who want to contribute or run from source:

### Developer Requirements

- PHP 8.2 or higher
- Node.js 18 or higher  
- Composer
- npm or yarn
- OpenAI API key

### Installation from Source

```bash
# Clone the repository
git clone https://github.com/vijaythecoder/clueless.git
cd clueless

# Install dependencies
composer install
npm install

# Run the desktop app
composer native:dev
```

That's it! The app will handle database setup automatically.

> **Need detailed setup?** Check out our [Contributing Guide](CONTRIBUTING.md) for complete installation instructions, environment configuration, and development commands.

### Microsoft Teams Capture

Teams meeting capture uses Recall.ai and a dedicated, deny-by-default webhook ingress process. See the [Recall Teams setup guide](docs/recall-teams-setup.md) before exposing a local endpoint or creating a meeting bot.

## Tech Stack

- **Backend**: Laravel 12.0 (PHP 8.2+)
- **Frontend**: Vue 3.5.13 with TypeScript and Inertia.js
- **Desktop**: NativePHP/Electron
- **AI**: OpenAI Realtime API for transcription and analysis
- **Styling**: Tailwind CSS 4.1.1
- **Build**: Vite 6
- **Database**: SQLite for local conversation storage

## Usage

1. **Start a Meeting**: Launch the app and begin a new conversation session
2. **Real-time Transcription**: The app will automatically transcribe all audio in real-time
3. **Review Insights**: During or after the meeting, review AI-generated insights and summaries
4. **Extract Action Items**: View automatically identified action items and tasks
5. **Store Conversations**: All meetings are stored locally for future reference and analysis


## Contributing

Contributions are welcome! Please check out our [Contributing Guide](CONTRIBUTING.md) for:
- Development setup
- Code standards
- Pull request process
- Testing guidelines

## Star History

[![Star History Chart](https://api.star-history.com/svg?repos=vijaythecoder/clueless&type=Date)](https://www.star-history.com/#vijaythecoder/clueless&Date)

## Stats
![Alt](https://repobeats.axiom.co/api/embed/2dfb32df45f325d43afe9d5f8d83b06c9b29e542.svg "Repobeats analytics image")

## License

Clueless is open source under the [GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0). Copyright © 2025–2026 Vijay Tupakula.

- ✅ **Use it** for free: personally, at work, or across your company
- ✅ **Modify and self-host it** on your own infrastructure
- ✅ **Share it**, as long as you keep it under the AGPL-3.0
- ⚠️ **If you run a modified version as a service for others**, you must offer them its full source code under the AGPL-3.0

Earlier versions, including the v1.0.0 release, were published under the MIT License with the Commons Clause, and copies obtained then stay under those terms.

The Clueless name and logo aren't covered by the license. Please don't use them for your own fork or service without permission.

Need different terms, for example to embed Clueless in a closed-source product? Reach out on [Discord](https://discord.gg/PhPMPrxcKw) or open an issue about a commercial license.

### Contributing

Contributors sign our [Contributor License Agreement](CLA.md) once, by replying to a bot comment on their first pull request. You keep ownership of your work. The CLA lets the project also offer Clueless under commercial terms, which funds its development, and it promises that every accepted contribution stays available under an open source license. See [CONTRIBUTING.md](CONTRIBUTING.md).
