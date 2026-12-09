import { useState } from 'react'

type Props = {
  list: 'pro' | 'seller'
  noteLabel: string
  notePlaceholder: string
  button: string
  done: string
}

export default function WaitlistForm({ list, noteLabel, notePlaceholder, button, done }: Props) {
  const [state, setState] = useState<'idle' | 'sending' | 'done' | 'error'>('idle')
  const [error, setError] = useState('')

  async function submit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault()
    const form = new FormData(e.currentTarget)
    setState('sending')
    try {
      const res = await fetch('/api/waitlist', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          list,
          email: form.get('email'),
          note: form.get('note'),
          website: form.get('website'),
        }),
      })
      const data = await res.json().catch(() => ({}))
      if (!res.ok) throw new Error(data.error || 'Something went wrong. Try again.')
      setState('done')
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Something went wrong. Try again.')
      setState('error')
    }
  }

  if (state === 'done') {
    return (
      <p role="status" className="rounded-lg border border-line bg-bg-soft px-4 py-3 text-sm">
        {done}
      </p>
    )
  }

  const id = (name: string) => `${list}-${name}`
  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      <label htmlFor={id('email')} className="text-sm font-medium">
        Email
      </label>
      <input
        id={id('email')}
        name="email"
        type="email"
        required
        autoComplete="email"
        placeholder="you@example.com"
        className="rounded-lg border border-line bg-bg px-3 py-2 text-fg outline-none focus:border-brand"
      />
      <label htmlFor={id('note')} className="text-sm font-medium">
        {noteLabel} <span className="font-normal text-muted">(optional)</span>
      </label>
      <input
        id={id('note')}
        name="note"
        type="text"
        maxLength={500}
        placeholder={notePlaceholder}
        className="rounded-lg border border-line bg-bg px-3 py-2 text-fg outline-none focus:border-brand"
      />
      <input name="website" type="text" tabIndex={-1} autoComplete="off" aria-hidden className="hidden" />
      <button
        type="submit"
        disabled={state === 'sending'}
        className="mt-1 rounded-[3px] bg-rust px-4 py-2.5 text-[15px] font-semibold text-white hover:bg-rust/85 disabled:opacity-60 dark:text-[#160a04]"
      >
        {state === 'sending' ? 'Joining…' : button}
      </button>
      {state === 'error' && (
        <p role="alert" className="text-sm text-bad">
          {error}
        </p>
      )}
    </form>
  )
}
