import Navbar from '../../components/site/Navbar' with { island: 'load' }
import WaitlistForm from '../../components/pro/WaitlistForm' with { island: 'visible' }
import Footer from '../../components/site/Footer'
import { messages } from '../../lib/i18n'
import { localizedNav } from '../../lib/nav'

const LOCALE = 'en'

export default function Pro() {
  const m = messages(LOCALE)
  return (
    <div className="min-h-screen bg-bg text-fg">
      <header className="sticky top-0 z-50 border-b border-line bg-bg/85 backdrop-blur-md">
        <Navbar currentPath="/pro" locale={LOCALE} ui={m.ui} nav={localizedNav(LOCALE)} />
      </header>
      <div className="px-5 pt-12 pb-20 sm:px-8">
        <main id="main-content" className="mx-auto max-w-4xl" tabIndex={-1}>
          <div className="flex items-center gap-3 sm:gap-4">
            <img src="/logo-mark.png" width={64} height={64} alt="" className="h-11 w-11 shrink-0 sm:h-16 sm:w-16" />
            <h1 className="font-display text-[1.75rem] leading-none whitespace-nowrap font-semibold tracking-[-0.02em] sm:text-5xl">
              <span className="text-rust">Rust</span> Anything{' '}
              <span className="ml-1 inline-block rounded-md border-2 border-rust px-2 py-1 align-middle text-[0.5em] leading-none text-rust">
                Pro
              </span>
            </h1>
          </div>
          <div className="void-md mt-6 max-w-2xl">
            <p>
              Rust Anything stays free and open source. Pro adds what I use on real ports: private skills and a hosted
              index that tells your agent which crate replaces each package and how to fix the output mismatches a
              diff finds, before it writes the Rust. It works in Claude Code and any MCP client.
            </p>
          </div>

          <div className="mt-10 grid gap-6 md:grid-cols-2">
            <section id="pro" aria-labelledby="pro-title" className="flex flex-col rounded-xl border border-line bg-card p-6">
              <h2 id="pro-title" className="text-xl font-semibold">
                Join the Pro waitlist
              </h2>
              <ul className="mt-3 mb-5 list-disc space-y-1.5 pl-5 text-sm text-muted">
                <li>Private skills from the maker of Rust Anything</li>
                <li>Crate lookup for npm and PyPI packages, and fixes for common Rust output mismatches</li>
                <li>One subscription for every private skill on the site</li>
              </ul>
              <div className="mt-auto">
                <WaitlistForm
                  list="pro"
                  noteLabel="What are you porting?"
                  notePlaceholder="A Node CLI, a Python service…"
                  button="Join the Pro waitlist"
                  done="You're on the Pro waitlist. I'll email you once when it opens."
                />
              </div>
            </section>

            <section id="sell" aria-labelledby="sell-title" className="flex flex-col rounded-xl border border-line bg-card p-6">
              <h2 id="sell-title" className="text-xl font-semibold">
                Sell your skills here
              </h2>
              <ul className="mt-3 mb-5 list-disc space-y-1.5 pl-5 text-sm text-muted">
                <li>For open-source maintainers and skill authors: publish paid skills next to Rust Anything's</li>
                <li>Subscribers get them through one MCP server, no files to send</li>
                <li>You're paid a share of each subscription based on how much your skills are used</li>
              </ul>
              <div className="mt-auto">
                <WaitlistForm
                  list="seller"
                  noteLabel="What do your skills do?"
                  notePlaceholder="Code review for Go, Terraform audits…"
                  button="Join the seller waitlist"
                  done="You're on the seller waitlist. I'll email you once when it opens."
                />
              </div>
            </section>
          </div>

          <p className="mt-8 text-sm text-muted">
            No payment now. Your email is only used to tell you when this opens. Questions:{' '}
            <a className="underline hover:text-fg" href="mailto:hello@rustanything.ai">
              hello@rustanything.ai
            </a>
            .
          </p>
        </main>
      </div>
      <Footer locale={LOCALE} />
    </div>
  )
}
