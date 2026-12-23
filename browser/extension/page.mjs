// Serialized by scripting.executeScript. Do not reference module-level bindings.
export function inspectPage(command, url, draft) {
  if (location.href !== url || window !== window.top) return { error: 'changed' }
  const shown = e => e.getClientRects().length > 0 && !e.closest('[hidden],[inert]') &&
    getComputedStyle(e).visibility === 'visible'
  // Words around a control, without what is typed or offered inside other controls.
  const words = node => {
    const walk = document.createTreeWalker(node, NodeFilter.SHOW_TEXT)
    const parts = []
    while (walk.nextNode()) {
      if (!walk.currentNode.parentElement.closest('textarea,select,button,script,style'))
        parts.push(walk.currentNode.textContent)
    }
    return parts.join(' ')
  }
  const tidy = text => (text || '').trim().replace(/\s+/g, ' ')
  const names = e => [
    ...Array.from(e.labels || [], words),
    ...(e.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean)
      .map(id => document.getElementById(id)).filter(Boolean).map(words),
    e.getAttribute('aria-label'), e.getAttribute('placeholder'), e.getAttribute('title'),
    e.getAttribute('name'), e.id
  ].map(tidy).filter(Boolean)
  const label = e => (names(e)[0] || '').slice(0, 72)
  const fields = [...document.querySelectorAll('input,select,textarea')]
  if (command === 'check' || command === 'focus') {
    // Inspect validity flags, never read the values of ordinary form fields.
    const groups = new Set()
    const missing = fields.filter(e => {
      if (!e.willValidate || !e.validity.valueMissing || !shown(e)) return false
      if (e.type !== 'radio') return true
      // One question, however many answers it offers.
      const group = [...groups].find(g => g.name === e.name && g.form === e.form)
      if (!group) groups.add(e)
      return !group
    })
    if (command === 'focus') {
      missing[0]?.focus()
      return { focused: !!missing.length }
    }
    const recurring = /авто(?:матическ\S*\s+)?[ -]?(?:продлен|продлён|списан|плат[её]ж)|пробн\S* (?:период|подписк)|каждый месяц|ежемесячн|auto[ -]?renew|renews? automatically|free trial|billed (?:monthly|annually)|recurring (?:charge|payment)/iu
    const subscription = /подписк|рассылк|subscribe|subscription|newsletter|(?<!бес)платн|marketing/i
    const checked = fields.filter(e => e.type === 'checkbox' && e.checked && shown(e) &&
      !e.matches(':disabled') && (subscription.test(names(e)) || recurring.test(names(e))))
    const text = (document.body?.innerText || '').slice(0, 100000)
    return { missing: missing.length, first: missing.length ? label(missing[0]) : '',
      recurring: recurring.test(text), checked: checked.length }
  }

  const areas = fields.filter(e => e.tagName === 'TEXTAREA')
  // A control named "id" hides the property of its form, so attributes are read instead.
  const key = e => JSON.stringify([e.id, e.name, e.form?.getAttribute('id') || '', label(e)])
  const box = document.activeElement
  if (!areas.includes(box) || !shown(box) || box.closest('[aria-hidden="true"]') ||
      getComputedStyle(box).opacity === '0' || box.matches(':disabled,[readonly]') ||
      !(box.id || box.name) || areas.some(e => e !== box && (box.id ? e.id === box.id :
        e.name === box.name && e.form === box.form)))
    return { error: 'field' }
  const secret = /passw|passphrase|пароль|пароля|one.time|\botp\b|\b2fa\b|card.?(?:number|no\b)|cardnumber|cc-|\bcv[vc]2?\b|\biban\b|\bpin\b|пин.?код|номер.{0,8}карт|код подтвержд|код из (?:смс|sms)|cookie/i
  const guarded = /secret|token|private.?key|api.?key|access.?key|recovery|mnemonic|seed.?phrase|секрет|(?<![а-яё])ключ(?!ев|иц)|сид.?фраз|плат[её]ж/i
  const about = names(box).join('\n') + '\n' + (box.getAttribute('autocomplete') || '')
  const off = e => (e?.getAttribute('autocomplete') || '').trim().toLowerCase() === 'off'
  // A form that also asks for a password, a code or a card is left alone as a whole.
  const beside = fields.some(e => e.form === box.form && e !== box && e.type !== 'hidden' &&
    (box.form || e.type === 'password') && (e.type === 'password' ||
      secret.test(names(e).join('\n') + '\n' + (e.getAttribute('autocomplete') || ''))))
  if (secret.test(about) || guarded.test(about) || off(box) || off(box.form) || beside)
    return { error: 'private' }
  if (command === 'save') {
    const text = box.value
    if (!text.trim() || text.length > 12000) return { error: 'length' }
    if (/private key|bearer\s+\S|authorization\s*:|cookie\s*:|(?:passw(?:or)?d|пароль|api[_-]?key|secret|token)\s*(?:[:=]|is\s|[-–—]\s)|\b(?:sk|pk|rk)[-_][\w-]{12,}|\bgh[a-z]_\w{16,}|github_pat_|\bAKIA[A-Z\d]{12,}|\beyJ[\w-]{8,}\.[\w-]{8,}|:\/\/[^\s\/:@]+:[^\s\/@]+@|(?:\d[ -]?){13,19}|^\s*\d{4,8}\s*$|(?:(?<![а-яё])код|\botp|\bcode|\bpin\b)\D{0,12}\d{4,8}|\bcv[vc]2?\D{0,5}\d{3,4}/i.test(text))
      return { error: 'private' }
    return { field: key(box), text }
  }
  if (command !== 'restore' || draft?.field !== key(box)) return { error: 'changed' }
  if (box.value !== '') return { error: 'occupied' }
  if (box.maxLength >= 0 && draft.text.length > box.maxLength) return { error: 'length' }
  box.value = draft.text
  box.dispatchEvent(new Event('input', { bubbles: true }))
  return box.isConnected && box.value === draft.text ? { restored: true } : { error: 'rejected' }
}

export async function fingerprint(url) {
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(url))
  return Array.from(new Uint8Array(digest), n => n.toString(16).padStart(2, '0')).join('')
}

export function allowed(url) {
  try {
    const u = new URL(url)
    return !u.username && !u.password && (u.protocol === 'https:' ||
      (u.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(u.hostname)))
  } catch { return false }
}
