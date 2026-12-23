const drafts = chrome.storage.session
chrome.tabs.onRemoved.addListener(id => drafts.remove('draft-' + id))
// The browser may swap a tab for a prerendered copy under a new number: the draft goes with it.
chrome.tabs.onReplaced.addListener(async (added, removed) => {
  const old = 'draft-' + removed
  const saved = (await drafts.get(old))[old]
  if (!saved) return
  await drafts.set({ ['draft-' + added]: saved })
  await drafts.remove(old)
})
