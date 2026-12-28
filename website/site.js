const tabs = Array.from(document.querySelectorAll('[role=tab]'))
function selectTab(selected) {
  for (const tab of tabs) {
    const active = selected === tab
    tab.tabIndex = active ? 0 : -1
    tab.setAttribute('aria-selected', String(active))
    document.getElementById(tab.getAttribute('aria-controls')).hidden = !active
  }
}
tabs.forEach((tab, i) => {
  tab.addEventListener('click', () => selectTab(tab))
  tab.addEventListener('keydown', event => {
    const index = {ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: tabs.length - 1}[event.key]
    if (typeof index !== 'number') return
    event.preventDefault()
    const next = tabs[(index + tabs.length) % tabs.length]
    selectTab(next)
    next.focus()
  })
})
document.getElementById('watch')?.addEventListener('click', () => {
  const video = document.querySelector('video')
  video.play().catch(() => video.focus())
})
for (const button of document.querySelectorAll('.copy')) {
  button.addEventListener('click', async () => {
    const source = button.parentElement.querySelector('code')
    const status = button.querySelector('span')
    try {
      await navigator.clipboard.writeText(source.textContent)
      status.textContent = 'Copied'
    } catch {
      window.getSelection().selectAllChildren(source)
      status.textContent = 'Selected'
    }
    setTimeout(() => { status.textContent = 'Copy' }, 2200)
  })
}
