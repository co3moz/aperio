// Pieces more than one screen uses.

import { motion } from 'motion/react'
import { ArrowLeftIcon, RefreshCwIcon } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import type { Refusal } from './api.ts'
import { LANGUAGES, systemLanguage, t } from './i18n.ts'
import { BOUNCE, Press, Reveal, STEP } from './moves.tsx'
import { explain } from './reasons.ts'

/** What went wrong. It shakes its head as it says so. */
export function Problem({ refusal }: { refusal: Refusal | null }) {
  // Kept while it goes, so that it does not empty before it is gone.
  const [last, setLast] = useState(refusal)
  if (refusal && refusal !== last) setLast(refusal)
  const shown = refusal ?? last
  const { sentence, detail } = shown ? explain(shown) : { sentence: '', detail: '' }
  return (
    <Reveal open={refusal !== null}>
      <motion.div
        key={sentence + detail}
        className="problem"
        role="alert"
        animate={{ x: [0, -9, 8, -6, 4, 0] }}
        transition={{ duration: 0.42 }}
      >
        <p>{t(sentence)}</p>
        {detail && <p className="detail">{detail}</p>}
      </motion.div>
    </Reveal>
  )
}

/** Something to know that is nobody's fault. */
export function Caution({ show, children }: { show: boolean; children: ReactNode }) {
  return (
    <Reveal open={show}>
      <p className="caution">{children}</p>
    </Reveal>
  )
}

export function Field(props: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <label className="field">
      <span>{props.label}</span>
      {props.children}
      {props.hint && <small>{props.hint}</small>}
    </label>
  )
}

/** A large button that says what it leads to. */
export function Choice(props: {
  icon: ReactNode
  title: string
  hint: string
  onClick: () => void
}) {
  return (
    <motion.button
      type="button"
      className="choice"
      title={props.hint}
      layout="position"
      variants={STEP}
      whileHover="over"
      whileTap={{ scale: 0.97 }}
      onClick={props.onClick}
    >
      <motion.span
        className="badge"
        variants={{ over: { rotate: [0, -10, 9, -4, 0], scale: 1.12 } }}
        transition={{ duration: 0.45 }}
      >
        {props.icon}
      </motion.span>
      <span className="words">
        <strong>{props.title}</strong>
        <small>{props.hint}</small>
      </span>
      <motion.span className="go" variants={{ over: { x: 5, opacity: 1 } }} aria-hidden="true">
        ›
      </motion.span>
    </motion.button>
  )
}

/** On or off. While what it does is under way, it says so itself. */
export function Switch(props: {
  label: string
  on: boolean
  onChange: (on: boolean) => unknown
}) {
  const { on } = props
  const [pending, setPending] = useState(false)
  const turn = async () => {
    setPending(true)
    try {
      await props.onChange(!on)
    } finally {
      setPending(false)
    }
  }
  return (
    <motion.button
      type="button"
      role="switch"
      className="switch"
      aria-checked={on}
      aria-label={props.label}
      aria-busy={pending}
      disabled={pending}
      whileTap="press"
      onClick={() => void turn()}
    >
      <motion.span
        className="thumb"
        initial={false}
        animate={{ x: on ? 20 : 0 }}
        variants={{ press: { width: 28, x: on ? 14 : 0 } }}
        transition={BOUNCE}
      />
    </motion.button>
  )
}

export function Toggle(props: {
  label: string
  hint?: string
  on: boolean
  onChange: (on: boolean) => unknown
}) {
  return (
    <div className="toggle">
      <span>
        {props.label}
        {props.hint && <small>{props.hint}</small>}
      </span>
      <Switch label={props.label} on={props.on} onChange={props.onChange} />
    </div>
  )
}

/** Which language the window speaks. */
export function LanguageSelect(props: {
  chosen: string | null
  onChoose: (language: string | null) => void
}) {
  return (
    <select
      aria-label={t('Language')}
      value={props.chosen ?? ''}
      onChange={(e) => props.onChoose(e.target.value || null)}
    >
      <option value="">{t('As the computer ({language})', { language: systemLanguage() })}</option>
      {LANGUAGES.map((l) => (
        <option key={l.code} value={l.code} lang={l.code}>
          {l.label}
        </option>
      ))}
    </select>
  )
}

/** One of a few, with what is chosen sliding from one to the other. */
export function Segments<T extends string>(props: {
  name: string
  value: T
  options: { value: T; label: string }[]
  onChange: (value: T) => void
}) {
  return (
    <div className="segments" role="radiogroup">
      {props.options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={o.value === props.value}
          onClick={() => props.onChange(o.value)}
        >
          {o.value === props.value && (
            <motion.span layoutId={props.name} className="chosen-one" transition={BOUNCE} />
          )}
          <span>{o.label}</span>
        </button>
      ))}
    </div>
  )
}

export function Back({ onClick }: { onClick: () => void }) {
  return (
    <Press className="back" onClick={onClick} whileHover={{ x: -4 }}>
      <ArrowLeftIcon size={18} /> {t('Back')}
    </Press>
  )
}

/** The heading of a list that can be looked for again. */
export function LookFor(props: { title: string; looking: boolean; onLook: () => void }) {
  return (
    <div className="title">
      <h1>{props.title}</h1>
      <Press
        className="quiet"
        title={t('Look again')}
        aria-label={t('Look again')}
        onClick={props.onLook}
      >
        <motion.span
          className="swap"
          animate={props.looking ? { rotate: 360 } : { rotate: 0 }}
          transition={
            props.looking ? { duration: 0.8, ease: 'linear', repeat: Infinity } : { duration: 0 }
          }
        >
          <RefreshCwIcon size={18} />
        </motion.span>
      </Press>
    </div>
  )
}

/** Where a list is going to be. */
export function Waiting({ rows = 4 }: { rows?: number }) {
  return (
    <div className="waiting-list" aria-hidden="true">
      {Array.from({ length: rows }, (_, n) => (
        <motion.div
          key={n}
          className="shimmer"
          initial={{ opacity: 0, y: 10 }}
          animate={{ opacity: 1 - n * 0.2, y: 0 }}
          transition={{ delay: n * 0.06 }}
        />
      ))}
    </div>
  )
}

/** A question before something that cannot be taken back. */
export function Confirm(props: {
  question: string
  action: string
  onYes: () => void
  onNo: () => void
}) {
  return (
    <>
      <p>{props.question}</p>
      <div className="answers">
        <Press onClick={props.onNo} autoFocus>
          {t('Cancel')}
        </Press>
        <Press className="danger" onClick={props.onYes}>
          {props.action}
        </Press>
      </div>
    </>
  )
}
