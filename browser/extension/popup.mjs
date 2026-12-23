import { allowed, fingerprint, inspectPage } from './page.mjs'

const el = id => document.getElementById(id)
const say = (id, ...values) => chrome.i18n.getMessage(id, values.map(String))
document.documentElement.lang = say('lang')
for (const e of document.querySelectorAll('[data-text]')) e.textContent = say(e.dataset.text)

const store = chrome.storage.session
const [tab] = await chrome.tabs.query({ active: true, currentWindow: true })
const url = tab?.url
const key = 'draft-' + tab?.id
const usable = allowed(url) && !tab.incognito
const hash = usable ? await fingerprint(url) : null
const errors = {
  field: 'errorField', changed: 'errorChanged', occupied: 'errorOccupied',
  length: 'errorLength', private: 'errorPrivate', rejected: 'errorRejected'
}
el('host').textContent = usable ? new URL(url).hostname : say('noAccess')

async function refresh() {
  const saved = (await store.get(key))[key]
  const here = saved?.page === hash
  el('save').hidden = !usable || !!saved
  el('restore').hidden = !saved || !here
  el('forget').hidden = !saved
  el('state').textContent = say(!saved ? 'stateEmpty' : here ? 'stateHere' : 'stateElsewhere')
  return saved
}

function report(result) {
  const lines = [result.missing
    ? say('missing', result.missing, result.first || say('nameless')) : say('complete')]
  if (result.recurring) lines.push(say('recurring'))
  if (result.checked) lines.push(say('checked', result.checked))
  lines.push(say('limits'))
  el('word').textContent = say(result.missing ? 'wordGaps' : 'wordFull')
  el('report').replaceChildren(...lines.map(line => {
    const row = document.createElement('span')
    row.textContent = line
    return row
  }))
  el('focus').hidden = !result.missing
}

async function run(command) {
  if (command === 'forget') {
    await store.remove(key)
    return say('forgotten')
  }
  const [current] = await chrome.tabs.query({ active: true, currentWindow: true })
  if (!usable || current?.id !== tab.id || current.url !== url) return say('errorAccess')
  const saved = await refresh()
  if (command === 'save' && saved) return ''
  if (command === 'restore' && saved?.page !== hash) return say('errorChanged')
  const [{ result }] = await chrome.scripting.executeScript({
    target: { tabId: tab.id }, func: inspectPage,
    args: [command, url, command === 'restore' ? saved : null]
  })
  if (result.error) return say(errors[result.error])
  switch (command) {
    case 'save':
      await store.set({ [key]: { page: hash, field: result.field, text: result.text } })
      return say('saved')
    case 'restore':
      return say('restored')
    case 'focus':
      if (result.focused) window.close()
      return result.focused ? '' : say('noGaps')
    default:
      report(result)
      return ''
  }
}

const buttons = [...document.querySelectorAll('button')]
function lock(busy) {
  for (const b of buttons) b.disabled = busy || (!usable && b.id !== 'forget')
}
for (const b of buttons) b.onclick = async () => {
  lock(true)
  el('message').textContent = ''
  let text
  try {
    text = await run(b.id)
    await refresh()
  } catch {
    text = say('errorAccess')
  }
  el('message').textContent = text
  lock(false)
  // The pressed button may be gone or have lost the focus while it was locked.
  if (document.activeElement === document.body)
    ((b.hidden && [...b.parentElement.children].find(x => x.tagName === 'BUTTON' && !x.hidden)) || b).focus()
}
lock(true)
await refresh()
lock(false)
if (!usable) {
  el('word').textContent = say('wordClosed')
  el('report').textContent = say('reportClosed')
}
