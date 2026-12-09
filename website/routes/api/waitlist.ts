import { defineHandler } from 'void'
import { kv } from 'void/kv'

const LISTS = ['pro', 'seller'] as const
type List = (typeof LISTS)[number]

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/

export const POST = defineHandler(async (c) => {
  const body = await c.req.json().catch(() => null)
  if (!body || typeof body !== 'object') return c.json({ error: 'Send JSON.' }, 400)
  const { list, email, note, website } = body as Record<string, unknown>
  if (typeof website === 'string' && website !== '') return c.json({ ok: true })
  if (!LISTS.includes(list as List)) return c.json({ error: 'Unknown list.' }, 400)
  if (typeof email !== 'string' || email.length > 254 || !EMAIL.test(email.trim())) {
    return c.json({ error: 'Enter a valid email address.' }, 400)
  }
  const clean = email.trim().toLowerCase()
  const key = `waitlist:${list}:${clean}`
  if (!(await kv.get(key))) {
    await kv.put(key, {
      email: clean,
      list,
      note: typeof note === 'string' ? note.slice(0, 500) : '',
      at: new Date().toISOString(),
    })
  }
  return c.json({ ok: true })
})
