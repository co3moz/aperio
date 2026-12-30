import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { SectionHeader } from './shared'

describe('SectionHeader', () => {
  const paragraph = 'Services that ask for capacity when they need it. '.repeat(4).trim()

  it('keeps a long description behind the info button until it is asked for', () => {
    const html = renderToStaticMarkup(<SectionHeader title="Autoscaling" description={paragraph} />)
    expect(html).toContain('aria-expanded="false"')
    expect(html).not.toContain(paragraph)
  })

  it('shows a sentence under the title, with no button', () => {
    const html = renderToStaticMarkup(<SectionHeader title="Health" description="Memory and store size." />)
    expect(html).toContain('Memory and store size.')
    expect(html).not.toContain('aria-expanded')
  })
})
