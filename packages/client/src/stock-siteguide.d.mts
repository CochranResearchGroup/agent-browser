export interface GuidePin {
  readonly name: string;
  readonly revision: string;
  readonly digest: string;
}

export function start(name: string, revision?: string): GuidePin;
export function decide(pin: GuidePin, state: string, origin: string,
  origins: Readonly<Record<string, readonly string[]>>): string;
