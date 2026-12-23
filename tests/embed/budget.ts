let kept = new Uint8Array(0)

export function tick(size: number): number {
    kept = new Uint8Array(size)
    kept[0] = 17
    return kept[0]
}
