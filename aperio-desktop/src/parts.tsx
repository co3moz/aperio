// Pieces more than one screen uses.

import type { ReactNode } from 'react'
import { LOGO_PATHS, LOGO_VIEWBOX } from '../../aperio-dashboard/src/lib/logo.ts'
import type { Refusal } from './api.ts'
import { t } from './i18n.ts'
import { explain } from './reasons.ts'

export function Logo({ size }: { size: number }) {
  return (
    <svg viewBox={LOGO_VIEWBOX} width={size} height={size} fill="currentColor" aria-hidden="true">
      {LOGO_PATHS.map((d) => (
        <path key={d.slice(0, 24)} d={d} />
      ))}
    </svg>
  )
}

export function Problem({ refusal }: { refusal: Refusal | null }) {
  if (!refusal) return null
  const { sentence, detail } = explain(refusal)
  return (
    <div className="problem" role="alert">
      <p>{t(sentence)}</p>
      {detail && <p className="detail">{detail}</p>}
    </div>
  )
}

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <label className="field">
      <span>{label}</span>
      {children}
      {hint && <small>{hint}</small>}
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
    <button type="button" className="choice" onClick={props.onClick}>
      {props.icon}
      <span>
        <strong>{props.title}</strong>
        <small>{props.hint}</small>
      </span>
    </button>
  )
}

export function Toggle(props: {
  label: string
  hint?: string
  on: boolean
  onChange: (on: boolean) => void
}) {
  return (
    <div className="toggle">
      <span>
        {props.label}
        {props.hint && <small>{props.hint}</small>}
      </span>
      <button
        type="button"
        role="switch"
        className="switch"
        aria-checked={props.on}
        aria-label={props.label}
        onClick={() => props.onChange(!props.on)}
      />
    </div>
  )
}
