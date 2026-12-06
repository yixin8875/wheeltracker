import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { XIcon } from 'lucide-react'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'
import { ConfirmDiscard } from './ConfirmDiscard'
import { useSheetFocus } from '@/lib/use-sheet-focus'
import {
  addEvent,
  type EntryKind,
  type NewEventReq,
  type Position,
} from './api'

interface EntryPreset {
  kind: EntryKind
  position?: Position
}

interface Props {
  today: string
  accountId: string
  preset?: EntryPreset
  onClose: () => void
  onSaved: (message: string) => void
}

const OPTION_ACTIONS: { kind: EntryKind; label: string }[] = [
  { kind: 'option_open_short', label: '卖出开仓' },
  { kind: 'option_close', label: '平仓' },
  { kind: 'option_expire', label: '到期作废' },
  { kind: 'option_assign', label: '被指派' },
]

const SHARE_ACTIONS: { kind: EntryKind; label: string }[] = [
  { kind: 'shares_buy', label: '买入股票' },
  { kind: 'shares_sell', label: '卖出股票' },
]

const OTHER_ACTIONS: { kind: EntryKind; label: string }[] = [
  { kind: 'dividend', label: '分红' },
  { kind: 'fee', label: '费用' },
  { kind: 'interest', label: '利息' },
  { kind: 'adjustment', label: '调整' },
  { kind: 'cash_deposit', label: '入金' },
  { kind: 'cash_withdrawal', label: '出金' },
]

const KIND_LABEL: Record<string, string> = Object.fromEntries(
  [...OPTION_ACTIONS, ...SHARE_ACTIONS, ...OTHER_ACTIONS].map((action) => [
    action.kind,
    action.label,
  ]),
)

const FIELD_INPUT = 'h-10 [&_input]:h-full [&_input]:leading-10'

type FieldKey = 'symbol' | 'date' | 'expiry' | 'strike' | 'qty' | 'price' | 'amount'
const FIELD_ORDER: FieldKey[] = ['symbol', 'date', 'expiry', 'strike', 'qty', 'price', 'amount']
const FIELD_LABELS: Record<FieldKey, string> = {
  symbol: '标的代码',
  date: '日期',
  expiry: '到期日',
  strike: '行权价',
  qty: '数量',
  price: '价格',
  amount: '金额',
}

function isOption(kind: EntryKind) {
  return kind.startsWith('option_')
}

function isCash(kind: EntryKind) {
  return kind === 'cash_deposit' || kind === 'cash_withdrawal'
}

function number(value: string) {
  const parsed = Number(value)
  return Number.isFinite(parsed) ? parsed : 0
}

function Field({
  label,
  wide,
  error,
  children,
}: {
  label: string
  wide?: boolean
  error?: string
  children: ReactNode
}) {
  return (
    <label
      className={cn(
        'flex min-w-0 flex-col gap-1.5 text-xs text-muted-foreground',
        wide && 'col-span-2',
      )}
    >
      <span>{label}</span>
      {children}
      {error && <span className="text-[11px] leading-tight text-destructive-foreground">{error}</span>}
    </label>
  )
}

function ChipButton({
  active,
  children,
  onClick,
}: {
  active: boolean
  children: ReactNode
  onClick: () => void
}) {
  return (
    <Button
      size="sm"
      variant={active ? 'secondary' : 'outline'}
      aria-pressed={active}
      onClick={onClick}
      className="rounded-full"
    >
      {children}
    </Button>
  )
}

export default function EntrySheet({
  today,
  accountId,
  preset,
  onClose,
  onSaved,
}: Props) {
  const [initial] = useState(() => ({
    kind: (preset?.kind ?? 'option_open_short') as EntryKind,
    right: ((preset?.position?.right as 'P' | 'C') ?? 'P') as 'P' | 'C',
    symbol: preset?.position?.symbol ?? '',
    date: today,
    qty: preset?.position ? String(preset.position.openQty) : '1',
    expiry: preset?.position?.expiry ?? '',
    strike: preset?.position ? String(preset.position.strike) : '',
  }))
  const [kind, setKind] = useState<EntryKind>(initial.kind)
  const [right, setRight] = useState<'P' | 'C'>(initial.right)
  const [symbol, setSymbol] = useState(initial.symbol)
  const [date, setDate] = useState(initial.date)
  const [qty, setQty] = useState(initial.qty)
  const [price, setPrice] = useState('')
  const [fees, setFees] = useState('0')
  const [amount, setAmount] = useState('')
  const [expiry, setExpiry] = useState(initial.expiry)
  const [strike, setStrike] = useState(initial.strike)
  const [note, setNote] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [attempted, setAttempted] = useState(false)
  const [fieldErrors, setFieldErrors] = useState<Partial<Record<FieldKey, string>>>({})
  const [confirmExit, setConfirmExit] = useState(false)
  const sheetRef = useRef<HTMLElement>(null)

  const option = isOption(kind)
  const cash = isCash(kind)
  const amountOnly = kind === 'fee' || kind === 'interest' || kind === 'adjustment'
  const shares = kind === 'shares_buy' || kind === 'shares_sell'

  const validate = () => {
    const next: Partial<Record<FieldKey, string>> = {}
    if (!date) next.date = '请选择日期。'
    if (!cash && !amountOnly && !symbol.trim()) next.symbol = '请填写标的代码。'
    if (option) {
      if (!expiry) next.expiry = '请选择到期日。'
      if (!strike || number(strike) <= 0) next.strike = '请输入有效行权价。'
      if (!qty || !Number.isInteger(number(qty)) || number(qty) <= 0) next.qty = '手数需为正整数。'
      if ((kind === 'option_open_short' || kind === 'option_close') && (price === '' || number(price) < 0)) {
        next.price = '请输入权利金。'
      }
    }
    if (shares) {
      if (!qty || !Number.isInteger(number(qty)) || number(qty) <= 0) next.qty = '股数需为正整数。'
      if (price === '' || number(price) <= 0) next.price = '请输入成交价。'
    }
    if (kind === 'dividend' && (price === '' || number(price) < 0)) {
      next.price = '请输入每股分红。'
    }
    if (cash && (amount === '' || number(amount) <= 0)) next.amount = '请输入金额。'
    if (amountOnly && amount === '') next.amount = '请输入金额。'
    return next
  }

  const missingRequired = () => {
    const missing: FieldKey[] = []
    if (!date) missing.push('date')
    if (!cash && !amountOnly && !symbol.trim()) missing.push('symbol')
    if (option) {
      if (!expiry) missing.push('expiry')
      if (!strike) missing.push('strike')
      if (!qty) missing.push('qty')
      if ((kind === 'option_open_short' || kind === 'option_close') && price === '') missing.push('price')
    }
    if (shares) {
      if (!qty) missing.push('qty')
      if (price === '') missing.push('price')
    }
    if (kind === 'dividend' && price === '') missing.push('price')
    if ((cash || amountOnly) && amount === '') missing.push('amount')
    return missing
  }

  const dirty =
    kind !== initial.kind ||
    right !== initial.right ||
    symbol !== initial.symbol ||
    date !== initial.date ||
    qty !== initial.qty ||
    expiry !== initial.expiry ||
    strike !== initial.strike ||
    price !== '' ||
    fees !== '0' ||
    amount !== '' ||
    note !== ''

  const requestClose = () => {
    if (confirmExit) {
      setConfirmExit(false)
      return
    }
    if (dirty) setConfirmExit(true)
    else onClose()
  }

  useSheetFocus(sheetRef, requestClose)

  useEffect(() => {
    if (!attempted) return
    setFieldErrors(validate())
  }, [attempted, kind, symbol, date, expiry, strike, qty, price, amount])

  const missing = missingRequired()

  const preview = useMemo(() => {
    const multiplier = 100
    const gross = number(price) * number(qty) * multiplier
    const net = gross - number(fees)
    const collateral =
      kind === 'option_open_short' ? number(strike) * multiplier * number(qty) : 0
    return { net, collateral }
  }, [kind, price, qty, fees, strike])

  const submit = async () => {
    setError('')
    setAttempted(true)
    const next = validate()
    setFieldErrors(next)
    const first = FIELD_ORDER.find((key) => next[key])
    if (first) {
      sheetRef.current
        ?.querySelector<HTMLElement>(`[data-field="${first}"]`)
        ?.focus()
      return
    }
    const req: NewEventReq = {
      accountId,
      date,
      kind,
      symbol: cash ? '' : symbol.trim().toUpperCase(),
      qty: option || shares || kind === 'dividend' ? Math.trunc(number(qty)) : 0,
      price: option || shares || kind === 'dividend' ? number(price) : 0,
      fees: option || shares ? number(fees) : 0,
      amount: cash || amountOnly ? number(amount) : 0,
      expiry: option ? expiry : null,
      strike: option ? number(strike) : null,
      right: option ? right : null,
      multiplier: null,
      note: note.trim() || null,
    }
    setBusy(true)
    try {
      await addEvent(req)
      onSaved(`${KIND_LABEL[kind] ?? kind}已保存`)
    } catch (failure) {
      setError(String(failure))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div
      className="fixed inset-0 z-40 flex animate-in items-end justify-center bg-black/40 backdrop-blur-sm duration-150 fade-in-0"
      onClick={requestClose}
      role="presentation"
    >
      <section
        ref={sheetRef}
        tabIndex={-1}
        className="max-h-[92dvh] w-full max-w-[30rem] animate-in overflow-y-auto overscroll-contain rounded-t-2xl border bg-background p-4 pb-[calc(1.5rem+env(safe-area-inset-bottom))] shadow-xl outline-none duration-300 fade-in-0 slide-in-from-bottom-6"
        role="dialog"
        aria-modal="true"
        aria-label="记一笔"
        onClick={(event) => event.stopPropagation()}
      >
        <header className="sticky top-0 z-10 -mx-4 flex items-center justify-between gap-3 border-b bg-background px-4 py-2.5">
          <h2 className="font-heading text-base font-semibold">记一笔</h2>
          <Button variant="ghost" size="icon-sm" onClick={requestClose} aria-label="关闭">
            <XIcon />
          </Button>
        </header>

        {confirmExit ? (
          <ConfirmDiscard
            title="放弃这次录入？"
            description="已经填写的内容不会保存。"
            onKeep={() => setConfirmExit(false)}
            onDiscard={onClose}
          />
        ) : (
        <div className="mt-4 flex flex-col gap-4">
          <div className="flex flex-col gap-1.5">
            <span className="text-[11px] font-medium text-muted-foreground">期权</span>
            <div className="flex flex-wrap gap-1.5" role="group" aria-label="期权操作">
              {OPTION_ACTIONS.map((action) => (
                <ChipButton
                  key={action.kind}
                  active={kind === action.kind}
                  onClick={() => setKind(action.kind)}
                >
                  {action.label}
                </ChipButton>
              ))}
            </div>
          </div>
          <div className="flex flex-col gap-1.5">
            <span className="text-[11px] font-medium text-muted-foreground">股票</span>
            <div className="flex flex-wrap gap-1.5" role="group" aria-label="股票操作">
              {SHARE_ACTIONS.map((action) => (
                <ChipButton
                  key={action.kind}
                  active={kind === action.kind}
                  onClick={() => setKind(action.kind)}
                >
                  {action.label}
                </ChipButton>
              ))}
            </div>
          </div>
          <div className="flex flex-col gap-1.5">
            <span className="text-[11px] font-medium text-muted-foreground">现金与其他</span>
            <div className="flex flex-wrap gap-1.5" role="group" aria-label="现金与其他操作">
              {OTHER_ACTIONS.map((action) => (
                <ChipButton
                  key={action.kind}
                  active={kind === action.kind}
                  onClick={() => setKind(action.kind)}
                >
                  {action.label}
                </ChipButton>
              ))}
            </div>
          </div>

          {option && (
            <div
              className="inline-flex w-full rounded-lg border bg-muted/40 p-0.5"
              role="group"
              aria-label="期权方向"
            >
              <Button
                size="sm"
                variant={right === 'P' ? 'secondary' : 'ghost'}
                aria-pressed={right === 'P'}
                className="flex-1"
                onClick={() => setRight('P')}
              >
                卖 Put
              </Button>
              <Button
                size="sm"
                variant={right === 'C' ? 'secondary' : 'ghost'}
                aria-pressed={right === 'C'}
                className="flex-1"
                onClick={() => setRight('C')}
              >
                卖 Call
              </Button>
            </div>
          )}

          <div className="grid grid-cols-2 gap-3">
            {!cash && !amountOnly && (
              <Field label="标的" wide error={fieldErrors.symbol}>
                <Input
                  className={FIELD_INPUT}
                  value={symbol}
                  onChange={(event) => setSymbol(event.target.value.toUpperCase())}
                  placeholder="AAPL"
                  autoCapitalize="characters"
                  inputMode="text"
                  data-field="symbol"
                  aria-invalid={Boolean(fieldErrors.symbol)}
                />
              </Field>
            )}
            <Field label="日期" error={fieldErrors.date}>
              <Input
                className={FIELD_INPUT}
                type="date"
                value={date}
                onChange={(event) => setDate(event.target.value)}
                data-field="date"
                aria-invalid={Boolean(fieldErrors.date)}
              />
            </Field>

            {option && (
              <>
                <Field label="到期日" error={fieldErrors.expiry}>
                  <Input
                    className={FIELD_INPUT}
                    type="date"
                    value={expiry}
                    onChange={(event) => setExpiry(event.target.value)}
                    data-field="expiry"
                    aria-invalid={Boolean(fieldErrors.expiry)}
                  />
                </Field>
                <Field label="行权价" error={fieldErrors.strike}>
                  <Input
                    className={FIELD_INPUT}
                    type="number"
                    inputMode="decimal"
                    value={strike}
                    onChange={(event) => setStrike(event.target.value)}
                    placeholder="150"
                    data-field="strike"
                    aria-invalid={Boolean(fieldErrors.strike)}
                  />
                </Field>
              </>
            )}

            {(option || shares) && (
              <>
                <Field label={option ? '手数' : '股数'} error={fieldErrors.qty}>
                  <Input
                    className={FIELD_INPUT}
                    type="number"
                    inputMode="numeric"
                    value={qty}
                    onChange={(event) => setQty(event.target.value)}
                    data-field="qty"
                    aria-invalid={Boolean(fieldErrors.qty)}
                  />
                </Field>
                <Field label={option ? '权利金 / 股' : '成交价'} error={fieldErrors.price}>
                  <Input
                    className={FIELD_INPUT}
                    type="number"
                    inputMode="decimal"
                    value={price}
                    onChange={(event) => setPrice(event.target.value)}
                    placeholder="0.00"
                    data-field="price"
                    aria-invalid={Boolean(fieldErrors.price)}
                  />
                </Field>
                <Field label="费用">
                  <Input
                    className={FIELD_INPUT}
                    type="number"
                    inputMode="decimal"
                    value={fees}
                    onChange={(event) => setFees(event.target.value)}
                  />
                </Field>
              </>
            )}

            {kind === 'dividend' && (
              <>
                <Field label="股数（可空）">
                  <Input
                    className={FIELD_INPUT}
                    type="number"
                    inputMode="numeric"
                    value={qty}
                    onChange={(event) => setQty(event.target.value)}
                  />
                </Field>
                <Field label="每股分红" error={fieldErrors.price}>
                  <Input
                    className={FIELD_INPUT}
                    type="number"
                    inputMode="decimal"
                    value={price}
                    onChange={(event) => setPrice(event.target.value)}
                    data-field="price"
                    aria-invalid={Boolean(fieldErrors.price)}
                  />
                </Field>
              </>
            )}

            {(cash || amountOnly) && (
              <Field label="金额" error={fieldErrors.amount}>
                <Input
                  className={FIELD_INPUT}
                  type="number"
                  inputMode="decimal"
                  value={amount}
                  onChange={(event) => setAmount(event.target.value)}
                  placeholder="0.00"
                  data-field="amount"
                  aria-invalid={Boolean(fieldErrors.amount)}
                />
              </Field>
            )}

            <Field label="备注" wide>
              <Input
                className={FIELD_INPUT}
                value={note}
                onChange={(event) => setNote(event.target.value)}
                placeholder="可选"
              />
            </Field>
          </div>

          {option && kind === 'option_open_short' && (
            <div className="grid grid-cols-2 gap-3 rounded-xl border bg-muted/40 px-3.5 py-3">
              <div className="flex min-w-0 flex-col gap-0.5">
                <span className="text-[11px] text-muted-foreground">净权利金</span>
                <strong className="num text-base font-medium">{preview.net.toFixed(2)}</strong>
              </div>
              <div className="flex min-w-0 flex-col gap-0.5">
                <span className="text-[11px] text-muted-foreground">占用资金</span>
                <strong className="num text-base font-medium">
                  {preview.collateral.toFixed(2)}
                </strong>
              </div>
            </div>
          )}

          {error && (
            <Alert variant="error" role="alert">
              <AlertDescription className="text-xs">{error}</AlertDescription>
            </Alert>
          )}

          {missing.length > 0 && (
            <p className="text-xs text-muted-foreground">
              还需填写：{missing.map((key) => FIELD_LABELS[key]).join('、')}
            </p>
          )}

          <Button
            size="xl"
            className="w-full"
            onClick={() => void submit()}
            disabled={busy || missing.length > 0}
          >
            {busy ? '保存中…' : '保存'}
          </Button>
        </div>
        )}
      </section>
    </div>
  )
}
