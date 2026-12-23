// The settings of a service that most never need: what the server keeps of it,
// how much of it there may be at once, and everything else the client knows.

import { PlusIcon, Trash2Icon } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import {
  blockAt,
  getAt,
  groupsOf,
  headersOf,
  OTHERS,
  restOfRule,
  rulesOf,
  setAt,
  typed,
  withHeaders,
  withLifetime,
  withRules,
  type Field as SchemaField,
  type HeaderEdit,
  type Rule,
} from './advanced.ts'
import { api, refusalOf, type Doc, type Refusal } from './api.ts'
import { t } from './i18n.ts'
import { Accordion, Entries, Press, Reveal } from './moves.tsx'
import { Field, Problem, Segments, Toggle } from './parts.tsx'

/** The settings while they are edited: in the forms, or as text, which may not
 *  be any settings for as long as somebody is typing. */
export interface Draft {
  settings: Doc
  text: string | null
}

export function Advanced({
  draft,
  onChange,
}: {
  draft: Draft
  onChange: (draft: Draft) => void
}) {
  const { settings, text } = draft
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const change = (next: Doc) => onChange({ settings: next, text: null })
  const set = groupsOf(settings)

  const to = (view: 'forms' | 'yaml') => {
    setRefusal(null)
    const turned =
      view === 'yaml'
        ? api.settingsToYaml(settings).then((written) => onChange({ settings, text: written }))
        : api.settingsFromYaml(text ?? '').then(change)
    turned.catch((e) => setRefusal(refusalOf(e)))
  }

  return (
    <Accordion
      className="advanced"
      title={t('More settings')}
      hint={set.length > 0 && <small>{set.map((group) => t(group)).join(', ')}</small>}
    >
      <Segments
        name="settings"
        value={text === null ? 'forms' : 'yaml'}
        options={[
          { value: 'forms', label: t('Forms') },
          { value: 'yaml', label: 'YAML' },
        ]}
        onChange={(view) => (view === 'yaml') === (text === null) && to(view)}
      />
      <Reveal open={text === null}>
        <div className="stack">
          <Cache settings={settings} onChange={change} />
          <Limits settings={settings} onChange={change} />
          <Headers settings={settings} onChange={change} />
          <Others settings={settings} onChange={change} />
        </div>
      </Reveal>
      <Reveal open={text !== null}>
        <Field
          label={t('As in aperio.yaml')}
          hint={t('What is under the name of the service there, without target, hostname and access')}
        >
          <textarea
            rows={14}
            spellCheck={false}
            value={text ?? ''}
            onChange={(e) => onChange({ settings, text: e.target.value })}
          />
        </Field>
      </Reveal>
      <Problem refusal={refusal} />
    </Accordion>
  )
}

interface PartProps {
  settings: Doc
  onChange: (settings: Doc) => void
}

function Group({ title, hint, children }: { title: string; hint?: string; children: ReactNode }) {
  return (
    <fieldset className="group">
      <legend>{title}</legend>
      {hint && <small>{hint}</small>}
      {children}
    </fieldset>
  )
}

interface Option {
  value: string
  title: string
}

function Choose(props: {
  label: string
  value: string
  options: Option[]
  onChange: (value: string) => void
}) {
  // A value the window has no word for stays what it is.
  const known = props.options.some((o) => o.value === props.value)
  return (
    <Field label={props.label}>
      <select value={props.value} onChange={(e) => props.onChange(e.target.value)}>
        {props.options.map((o) => (
          <option key={o.value} value={o.value}>
            {t(o.title)}
          </option>
        ))}
        {!known && <option value={props.value}>{props.value}</option>}
      </select>
    </Field>
  )
}

const STORAGE: Option[] = [
  { value: 'memory', title: 'In memory' },
  { value: 'persistent', title: 'On disk' },
  { value: 'auto', title: 'Large ones on disk' },
]

const AS_ABOVE: Option = { value: '', title: 'As above' }

const YES_NO: Option[] = [
  AS_ABOVE,
  { value: 'true', title: 'Yes' },
  { value: 'false', title: 'No' },
]

const QUERY: Option[] = [
  { value: 'default', title: 'Counts, without trackers' },
  { value: 'all', title: 'Counts' },
  { value: 'ignore', title: 'Does not count' },
]

/** A yes, a no, or neither, as a `select` has it. */
const choice = (value: unknown) => (typeof value === 'boolean' ? String(value) : '')
const chosen = (value: string) => (value === '' ? undefined : value === 'true')

function Cache({ settings, onChange }: PartProps) {
  const cache = blockAt(settings, 'cache')
  const [rules, setRules] = useState(() => rulesOf(settings))
  const set = (key: string, value: unknown) => onChange(setAt(settings, `cache.${key}`, value))
  const change = (next: Rule[]) => {
    setRules(next)
    onChange(withRules(settings, next))
  }
  const active = cache.enabled === true || rules.length > 0

  return (
    <Group
      title={t('Cache')}
      hint={t('The server keeps answers and gives them to the next visitor without asking here')}
    >
      <Toggle
        label={t('Keep answers')}
        on={cache.enabled === true}
        onChange={(on) => set('enabled', on || undefined)}
      />
      <Reveal open={active}>
        <div className="stack">
          <Toggle
            label={t('Give them out while this computer is off')}
            on={cache.offline === true}
            onChange={(on) => set('offline', on || undefined)}
          />
          <Toggle
            label={t('Ask whether an old one has changed before fetching it again')}
            on={cache.revalidate !== false}
            onChange={(on) => set('revalidate', on ? undefined : false)}
          />
          <Choose
            label={t('Where they are kept')}
            value={String(cache.storage ?? 'memory')}
            options={STORAGE}
            onChange={(value) => set('storage', value === 'memory' ? undefined : value)}
          />
          <Entries
            of={rules.map((one, at) => ({ one, at }))}
            // Its place is all a rule has: the path is what is being typed.
            id={({ at }) => String(at)}
            className="cards"
          >
            {({ one, at }) => (
              <RuleForm
                one={one}
                onChange={(next) => change(rules.map((r, i) => (i === at ? next : r)))}
                onDelete={() => change(rules.filter((_, i) => i !== at))}
              />
            )}
          </Entries>
          <Press onClick={() => setRules([...rules, { path: '', rule: {} }])}>
            <PlusIcon size={16} /> {t('A rule for some paths')}
          </Press>
        </div>
      </Reveal>
    </Group>
  )
}

function RuleForm(props: { one: Rule; onChange: (rule: Rule) => void; onDelete: () => void }) {
  const { path, rule } = props.one
  const set = (key: string, value: unknown) =>
    props.onChange({ path, rule: setAt(rule, key, value) })
  const rest = restOfRule(rule)
  return (
    <div className="rule">
      <div className="row">
        <input
          aria-label={t('Paths')}
          placeholder="/images/**"
          spellCheck={false}
          value={path}
          onChange={(e) => props.onChange({ path: e.target.value, rule })}
        />
        <Press
          className="quiet"
          title={t('Delete')}
          aria-label={t('Delete')}
          onClick={props.onDelete}
        >
          <Trash2Icon size={16} />
        </Press>
      </div>
      <Toggle
        label={t('Keep answers')}
        on={rule.enabled !== false}
        onChange={(on) => set('enabled', on)}
      />
      <Reveal open={rule.enabled !== false}>
        <div className="stack">
          <div className="row">
            <Choose
              label={t('Where they are kept')}
              value={String(rule.storage ?? '')}
              options={[AS_ABOVE, ...STORAGE]}
              onChange={(value) => set('storage', value || undefined)}
            />
            <Choose
              label={t('While this computer is off')}
              value={choice(rule.offline)}
              options={YES_NO}
              onChange={(value) => set('offline', chosen(value))}
            />
          </div>
          <div className="row">
            {typeof rule.query !== 'object' && (
              <Choose
                label={t('What follows the "?"')}
                value={String(rule.query ?? 'default')}
                options={QUERY}
                onChange={(value) => set('query', value === 'default' ? undefined : value)}
              />
            )}
            <Field label={t('How long')}>
              <input
                placeholder={t('As the program says')}
                value={String(getAt(rule, 'ttl.default') ?? '')}
                onChange={(e) =>
                  props.onChange({ path, rule: withLifetime(rule, e.target.value) })
                }
              />
            </Field>
          </div>
          <Toggle
            label={t('Also for visitors with cookies')}
            on={rule.ignore_cookies === true}
            onChange={(on) => set('ignore_cookies', on || undefined)}
          />
        </div>
      </Reveal>
      {rest.length > 0 && <small>{t('And in YAML: {keys}', { keys: rest.join(', ') })}</small>}
    </div>
  )
}

const LIMITS: { path: string; title: string; example: string }[] = [
  { path: 'limits.concurrent_requests', title: 'Requests at once', example: '1000' },
  { path: 'limits.websockets', title: 'Open WebSockets', example: '100' },
  { path: 'limits.response_body', title: 'Largest answer', example: '500MB' },
  { path: 'limits.request_body', title: 'Largest upload', example: '50MB' },
  { path: 'timeout', title: 'Time to answer', example: '30s' },
]

function Limits({ settings, onChange }: PartProps) {
  return (
    <Group title={t('Limits')} hint={t('An empty one is no limit of its own')}>
      <div className="pairs">
        {LIMITS.map((limit) => (
          <Field key={limit.path} label={t(limit.title)}>
            <input
              placeholder={limit.example}
              value={String(getAt(settings, limit.path) ?? '')}
              onChange={(e) => onChange(setAt(settings, limit.path, typed(e.target.value)))}
            />
          </Field>
        ))}
      </div>
    </Group>
  )
}

/** What a header edit does, as one choice. */
interface Kind {
  side: HeaderEdit['side']
  what: HeaderEdit['what']
}

const HEADER_EDITS: (Kind & { title: string })[] = [
  { side: 'request', what: 'add', title: 'Set for the program' },
  { side: 'request', what: 'remove', title: 'Hide from the program' },
  { side: 'response', what: 'add', title: 'Set for the visitor' },
  { side: 'response', what: 'remove', title: 'Hide from the visitor' },
]

function Headers({ settings, onChange }: PartProps) {
  const [edits, setEdits] = useState(() => headersOf(settings))
  const change = (next: HeaderEdit[]) => {
    setEdits(next)
    onChange(withHeaders(settings, next))
  }
  const put = (at: number, part: Partial<HeaderEdit>) =>
    change(edits.map((e, i) => (i === at ? { ...e, ...part } : e)))
  return (
    <Group title={t('Headers')}>
      <Entries of={edits.map((edit, at) => ({ edit, at }))} id={({ at }) => String(at)} className="cards">
        {({ edit, at }) => (
          <div className="rule">
            <div className="row">
              <select
                aria-label={t('What to do with it')}
                value={`${edit.side} ${edit.what}`}
                onChange={(e) => {
                  const [side, what] = e.target.value.split(' ')
                  put(at, { side, what } as Kind)
                }}
              >
                {HEADER_EDITS.map(({ side, what, title }) => (
                  <option key={`${side} ${what}`} value={`${side} ${what}`}>
                    {t(title)}
                  </option>
                ))}
              </select>
              <Press
                className="quiet"
                title={t('Delete')}
                aria-label={t('Delete')}
                onClick={() => change(edits.filter((_, i) => i !== at))}
              >
                <Trash2Icon size={16} />
              </Press>
            </div>
            <div className="row">
              <input
                aria-label={t('Name')}
                placeholder="Origin"
                spellCheck={false}
                value={edit.name}
                onChange={(e) => put(at, { name: e.target.value })}
              />
              {edit.what === 'add' && (
                <input
                  aria-label={t('Value')}
                  placeholder={t('Value')}
                  spellCheck={false}
                  value={edit.value}
                  onChange={(e) => put(at, { value: e.target.value })}
                />
              )}
            </div>
          </div>
        )}
      </Entries>
      <Press
        onClick={() => setEdits([...edits, { side: 'request', what: 'add', name: '', value: '' }])}
      >
        <PlusIcon size={16} /> {t('A header')}
      </Press>
    </Group>
  )
}

function Others({ settings, onChange }: PartProps) {
  return (
    <Accordion className="group" title={t('Everything else')}>
      {OTHERS.map((field) => (
        <Other key={field.path} field={field} settings={settings} onChange={onChange} />
      ))}
    </Accordion>
  )
}

/** One setting as the schema has it: its key, what it does, and a field. */
function Other({ field, settings, onChange }: PartProps & { field: SchemaField }) {
  const value = getAt(settings, field.path)
  const set = (next: unknown) => onChange(setAt(settings, field.path, next))
  // The first paragraph says what it is; the others are for the reference.
  const about = field.description?.split('\n\n')[0]
  const inYaml = <small>{t('Edited as YAML')}</small>

  let editor: ReactNode
  switch (field.kind) {
    case 'object':
      // Many of these may also be written as one word or number.
      editor =
        value === undefined || typeof value === 'object'
          ? field.children?.map((child) => (
              <Other key={child.path} field={child} settings={settings} onChange={onChange} />
            ))
          : inYaml
      return (
        <div className="other-setting nested">
          <code>{field.key}</code>
          {about && <small>{about}</small>}
          {editor}
        </div>
      )
    case 'boolean':
      editor = (
        <select value={choice(value)} onChange={(e) => set(chosen(e.target.value))}>
          <option value="">{t('Not set')}</option>
          <option value="true">{t('Yes')}</option>
          <option value="false">{t('No')}</option>
        </select>
      )
      break
    case 'select':
      editor = (
        <select value={String(value ?? '')} onChange={(e) => set(e.target.value || undefined)}>
          <option value="">{t('Not set')}</option>
          {field.options?.map((o) => (
            <option key={o}>{o}</option>
          ))}
        </select>
      )
      break
    case 'stringList':
      editor = (
        <input
          placeholder={field.example}
          defaultValue={Array.isArray(value) ? value.join(', ') : ''}
          onChange={(e) => {
            const list = e.target.value.split(',').map((one) => one.trim())
            const said = list.filter(Boolean)
            set(said.length ? said : undefined)
          }}
        />
      )
      break
    case 'objectList':
    case 'objectMap':
    case 'unsupported':
      editor = inYaml
      break
    default:
      editor = (
        <input
          placeholder={field.example}
          value={String(value ?? '')}
          onChange={(e) =>
            set(field.kind === 'string' ? e.target.value || undefined : typed(e.target.value))
          }
        />
      )
  }
  return (
    <label className="other-setting">
      <code>{field.key}</code>
      {about && <small>{about}</small>}
      {editor}
    </label>
  )
}
