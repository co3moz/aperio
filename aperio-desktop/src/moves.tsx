// How things move here. One file, so that everything that opens opens the same
// way, and so that the feel of the app is changed in one place.

import {
  AnimatePresence,
  motion,
  type HTMLMotionProps,
  type Transition,
  type Variants,
} from 'motion/react'
import { useEffect, useState, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { Logo } from './Logo.tsx'

/** Quick, with a little life at the end. */
export const SPRING: Transition = { type: 'spring', stiffness: 420, damping: 32, mass: 0.8 }
/** For what is pressed or pops up. */
export const BOUNCE: Transition = { type: 'spring', stiffness: 520, damping: 18 }

/** A screen, which comes from the side it is on: what is further in from the
 *  right, and the way back from the left. */
const SCREEN: Variants = {
  from: (way: number) => ({ opacity: 0, x: 60 * way, scale: 0.97, filter: 'blur(6px)' }),
  here: { opacity: 1, x: 0, scale: 1, filter: 'blur(0px)' },
  gone: (way: number) => ({ opacity: 0, x: -40 * way, scale: 0.97, filter: 'blur(6px)' }),
}

export function Screens(props: { name: string; way: 1 | -1; children: ReactNode }) {
  return (
    <AnimatePresence mode="wait" custom={props.way} initial={false}>
      <motion.div
        key={props.name}
        className="screen"
        custom={props.way}
        variants={SCREEN}
        initial="from"
        animate="here"
        exit="gone"
        transition={{ ...SPRING, opacity: { duration: 0.16 }, filter: { duration: 0.16 } }}
      >
        {props.children}
      </motion.div>
    </AnimatePresence>
  )
}

/** Something that is there or not, and makes and gives back its room. */
export function Reveal({ open, children }: { open: boolean; children: ReactNode }) {
  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div
          className="reveal"
          initial={{ height: 0, opacity: 0 }}
          animate={{ height: 'auto', opacity: 1 }}
          exit={{ height: 0, opacity: 0 }}
          transition={{ ...SPRING, opacity: { duration: 0.2 } }}
        >
          <motion.div initial={{ y: -10, scale: 0.98 }} animate={{ y: 0, scale: 1 }} transition={SPRING}>
            {children}
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  )
}

/** A heading that opens what is under it. */
export function Accordion(props: {
  title: ReactNode
  hint?: ReactNode
  className?: string
  open?: boolean
  children: ReactNode
}) {
  const [open, setOpen] = useState(props.open ?? false)
  return (
    <div className={`accordion ${props.className ?? ''}`} data-open={open || undefined}>
      <button
        type="button"
        className="accordion-head"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <motion.svg
          viewBox="0 0 24 24"
          width={16}
          height={16}
          animate={{ rotate: open ? 90 : 0 }}
          transition={BOUNCE}
          aria-hidden="true"
        >
          <path d="m9 6 6 6-6 6" fill="none" stroke="currentColor" strokeWidth={2.4} />
        </motion.svg>
        <span>{props.title}</span>
        {props.hint}
      </button>
      <Reveal open={open}>
        <div className="accordion-body">{props.children}</div>
      </Reveal>
    </div>
  )
}

/** Things under each other, coming in one after the other. */
export function Cascade({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <motion.div
      className={className}
      initial="from"
      animate="here"
      variants={{ here: { transition: { staggerChildren: 0.045 } } }}
    >
      {children}
    </motion.div>
  )
}

export const STEP: Variants = {
  from: { opacity: 0, y: 18, scale: 0.97 },
  here: { opacity: 1, y: 0, scale: 1, transition: SPRING },
}

/** One of them. */
export const Step = (props: HTMLMotionProps<'div'>) => <motion.div variants={STEP} {...props} />

/** A list whose entries come, go and make room for each other. */
export function Entries<T>(props: {
  of: T[]
  id: (one: T) => string
  className: string
  children: (one: T) => ReactNode
}) {
  return (
    <motion.ul className={props.className} layout="position" transition={SPRING}>
      <AnimatePresence initial={false} mode="popLayout">
        {props.of.map((one) => (
          <motion.li
            key={props.id(one)}
            layout="position"
            initial={{ opacity: 0, scale: 0.85, y: 20 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.8, filter: 'blur(4px)' }}
            transition={SPRING}
          >
            {props.children(one)}
          </motion.li>
        ))}
      </AnimatePresence>
    </motion.ul>
  )
}

/** A button that gives when it is pressed. */
export const Press = (props: HTMLMotionProps<'button'>) => (
  <motion.button type="button" whileTap={{ scale: 0.95 }} transition={BOUNCE} {...props} />
)

/** One thing in the place of another: an icon that becomes a tick. */
export function Swap({ name, children }: { name: string; children: ReactNode }) {
  return (
    <AnimatePresence mode="wait" initial={false}>
      <motion.span
        key={name}
        className="swap"
        initial={{ opacity: 0, scale: 0.4, rotate: -30 }}
        animate={{ opacity: 1, scale: 1, rotate: 0 }}
        exit={{ opacity: 0, scale: 0.4, rotate: 30 }}
        transition={{ duration: 0.13 }}
      >
        {children}
      </motion.span>
    </AnimatePresence>
  )
}

/** Text that changes, as something passing by. */
export function Ticker({ text }: { text: string }) {
  return (
    <AnimatePresence mode="wait" initial={false}>
      <motion.span
        key={text}
        className="ticker"
        initial={{ opacity: 0, y: 9 }}
        animate={{ opacity: 1, y: 0 }}
        exit={{ opacity: 0, y: -9 }}
        transition={{ duration: 0.15 }}
      >
        {text}
      </motion.span>
    </AnimatePresence>
  )
}

/** A question that has to be answered first, over everything else. */
export function Sheet(props: { open: boolean; onClose: () => void; children: ReactNode }) {
  const { open, onClose } = props
  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose()
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [open, onClose])
  // Outside of what asks it, which may move or be cut off at its edges.
  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div
          className="backdrop"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          onClick={onClose}
        >
          <motion.div
            className="sheet"
            role="alertdialog"
            aria-modal="true"
            initial={{ y: 80, opacity: 0, scale: 0.94 }}
            animate={{ y: 0, opacity: 1, scale: 1 }}
            exit={{ y: 60, opacity: 0, scale: 0.96 }}
            transition={SPRING}
            onClick={(e) => e.stopPropagation()}
          >
            {props.children}
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  )
}

/** The mark with something going round it, for as long as something takes. */
export function Orbit({ size }: { size: number }) {
  return (
    <span className="orbit" style={{ width: size * 1.9, height: size * 1.9 }}>
      <motion.span
        className="ring"
        animate={{ rotate: 360 }}
        transition={{ duration: 1.5, ease: 'linear', repeat: Infinity }}
      />
      <motion.span
        className="ring inner"
        animate={{ rotate: -360 }}
        transition={{ duration: 2.3, ease: 'linear', repeat: Infinity }}
      />
      <motion.span
        animate={{ scale: [1, 1.1, 1] }}
        transition={{ duration: 1.5, ease: 'easeInOut', repeat: Infinity }}
      >
        <Logo size={size} />
      </motion.span>
    </span>
  )
}

const SPARKS = Array.from({ length: 16 }, (_, n) => ({
  angle: (n / 16) * Math.PI * 2 + (n % 2) * 0.2,
  far: 60 + (n % 4) * 26,
  size: 4 + (n % 3) * 2,
}))

/** A small celebration: something has just gone up. */
export function Sparks({ show }: { show: boolean }) {
  return (
    <AnimatePresence>
      {show && (
        <span className="sparks" aria-hidden="true">
          {SPARKS.map(({ angle, far, size }, n) => (
            <motion.i
              key={n}
              style={{ width: size, height: size }}
              initial={{ x: 0, y: 0, opacity: 1, scale: 0 }}
              animate={{
                x: Math.cos(angle) * far * 1.7,
                y: Math.sin(angle) * far * 0.6,
                opacity: [1, 1, 0],
                scale: [0, 1.3, 0.3],
              }}
              transition={{ duration: 0.9, ease: 'easeOut' }}
            />
          ))}
        </span>
      )}
    </AnimatePresence>
  )
}
