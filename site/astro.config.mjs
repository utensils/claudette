import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

export default defineConfig({
  site: 'https://utensils.github.io',
  base: '/claudette',
  // Redirects from old slugs that have been published. Keep these even after
  // the slug is renamed so external links / bookmarks don't 404.
  // Note: Astro applies the `base` prefix to source paths but not to
  // destination paths, so the destination must include `/claudette` itself.
  redirects: {
    '/features/alternative-backends': '/claudette/features/providers',
  },
  integrations: [
    starlight({
      title: 'Claudette',
      description:
        'A beautiful desktop orchestrator for parallel Claude Code, Codex, and Antigravity agents.',
      favicon: '/favicon.png',
      social: [
        {
          icon: 'discord',
          label: 'Discord',
          href: 'https://discord.gg/JQdfT3Z67F',
        },
        {
          icon: 'reddit',
          label: 'r/ClaudetteApp',
          href: 'https://www.reddit.com/r/ClaudetteApp/',
        },
        {
          icon: 'github',
          label: 'GitHub',
          href: 'https://github.com/utensils/Claudette',
        },
      ],
      customCss: [
        // Design tokens generated from the app's theme.css by
        // scripts/gen-tokens.mjs (runs before dev and build). Must come first.
        './src/styles/tokens.generated.css',
        // Bundled Latin subsets: no third-party font requests, works offline.
        // Inter is the UI face, JetBrains Mono carries code and every
        // number, Silkscreen (400 + 700) is the wordmark and brand moments.
        '@fontsource/inter/latin-400.css',
        '@fontsource/inter/latin-500.css',
        '@fontsource/inter/latin-600.css',
        '@fontsource/jetbrains-mono/latin-400.css',
        '@fontsource/jetbrains-mono/latin-500.css',
        '@fontsource/silkscreen/latin-400.css',
        '@fontsource/silkscreen/latin-700.css',
        // Token bridge, header, sidebar and prose styles for every route.
        './src/styles/custom.css',
        // `homepage.css` is imported by `src/content/docs/index.mdx` so it
        // only loads on the splash homepage.
      ],
      components: {
        // Header: wordmark, primary nav, search, GitHub and Download.
        Header: './src/components/Header.astro',
        // Mascot + wordmark lockup (see Header.astro).
        SiteTitle: './src/components/SiteTitle.astro',
        // Breadcrumb above the page title on docs pages.
        PageTitle: './src/components/PageTitle.astro',
        // Injects Open Graph and Twitter Card meta tags for social link previews.
        Head: './src/components/Head.astro',
      },
      sidebar: [
        {
          label: 'Getting started',
          items: [
            { slug: 'getting-started/installation' },
            { slug: 'getting-started/first-workspace' },
            { slug: 'getting-started/workflow' },
          ],
        },
        {
          label: 'Core features',
          items: [
            { slug: 'features/claudette-chat' },
            { slug: 'features/parallel-agents' },
            { slug: 'features/factories' },
            { slug: 'features/factory-review-loops' },
            { slug: 'features/lua-workflows' },
            { slug: 'features/factory-oversight' },
            { slug: 'features/git-worktrees' },
            { slug: 'features/untrusted-code' },
            { slug: 'features/checkpoints-and-forking' },
            { slug: 'features/diff-viewer' },
            { slug: 'features/file-editor' },
            { slug: 'features/integrated-terminal' },
            { slug: 'features/task-history' },
            { slug: 'features/nested-agents' },
            { slug: 'features/notifications' },
            { slug: 'features/voice-input' },
            { slug: 'features/keyboard-shortcuts' },
            { slug: 'features/theming' },
            { slug: 'features/internationalization' },
          ],
        },
        {
          label: 'Agent providers',
          items: [
            { slug: 'features/providers' },
            { slug: 'features/providers/ollama' },
            { slug: 'features/providers/openai-codex' },
            { slug: 'features/providers/antigravity' },
            { slug: 'features/providers/grok' },
          ],
        },
        {
          label: 'Agent workflow',
          items: [
            { slug: 'features/agent-configuration' },
            { slug: 'features/plan-mode' },
            { slug: 'features/bots' },
            { slug: 'features/decision-plugins' },
            { slug: 'features/workflows-page' },
            { slug: 'features/workflows' },
            { slug: 'features/workflow-files' },
            { slug: 'features/agent-scheduling' },
            { slug: 'features/documents' },
            { slug: 'features/rich-blocks' },
            { slug: 'features/slash-commands' },
            { slug: 'features/pinned-prompts' },
            { slug: 'features/authentication' },
            { slug: 'features/claude-accounts' },
            { slug: 'features/usage-and-metrics' },
          ],
        },
        {
          label: 'Integrations',
          items: [
            { slug: 'features/scm-providers' },
            { slug: 'features/project-view-issues-prs' },
            { slug: 'features/mcp-servers' },
            { slug: 'features/per-repo-settings' },
            { slug: 'features/required-inputs' },
            { slug: 'features/claude-remote-control' },
          ],
        },
        {
          label: 'Remote and CLI',
          items: [
            { slug: 'features/remote-workspaces' },
            { slug: 'features/mobile-app' },
            { slug: 'features/cli-client' },
            { slug: 'features/relay' },
            { slug: 'features/sharing-documents' },
          ],
        },
        {
          label: 'Settings and trust',
          items: [
            { slug: 'features/settings' },
            { slug: 'features/shell-environment' },
            { slug: 'features/diagnostics' },
            { slug: 'features/experimental-features' },
            { slug: 'features/community-registry-trust' },
            { slug: 'privacy' },
          ],
        },
        {
          label: 'Quickstart',
          autogenerate: { directory: 'quickstart' },
        },
        {
          label: 'About',
          items: [
            { slug: 'built-with' },
            { slug: 'contributing-translations' },
          ],
        },
      ],
      editLink: {
        baseUrl: 'https://github.com/utensils/Claudette/edit/main/site/',
      },
      lastUpdated: true,
    }),
  ],
});
