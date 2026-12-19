; Counts up in decimal on the six-digit display, lighting it with the
; monitor's SCANDS routine. It assembles to the bytes of counter.ptp.
;
;   cargo run --release -p kim1 -- kim1/examples/counter.asm   (then GO)

DELAY   = $E0           ; how many scans to show each count

        *= $0200
start   CLD
        LDA #0
        STA INH         ; SCANDS shows POINTH POINTL INH
        STA POINTL
        STA POINTH
next    LDA #$10
        STA DELAY
show    JSR SCANDS      ; light the display once
        DEC DELAY
        BNE show
        SED             ; add 1, in decimal
        CLC
        LDA INH
        ADC #1
        STA INH
        LDA POINTL
        ADC #0
        STA POINTL
        LDA POINTH
        ADC #0
        STA POINTH
        CLD
        JMP next
        .END start
