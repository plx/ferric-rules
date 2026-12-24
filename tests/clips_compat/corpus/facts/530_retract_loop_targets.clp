; Loops, queries and sequences give FALSE at once after an error in an earlier
; target, so an `if` with such a condition retracts what its `else` names.
(deffacts d (a) (b) (c) (d) (e) (f) (g 1 2) (go))
(defrule while ?f <- (a) => (retract none (if (while TRUE do (break)) then 1 else ?f)))
(defrule count ?f <- (b) => (retract none (if (loop-for-count 2 do 1) then 1 else ?f)))
(defrule fields ?f <- (c) => (retract none (if (progn$ (?z (create$ 1)) TRUE) then 1 else ?f)))
(defrule progn ?f <- (d) => (retract none (if (progn 1 TRUE) then 1 else ?f)))
(defrule switch ?f <- (e) => (retract none (if (switch 1 (case 1 then TRUE)) then 1 else ?f)))
(defrule query ?f <- (f) => (retract none (if (any-factp ((?q go)) TRUE) then 1 else ?f)))
(defrule once ?f <- (g $?v) => (retract none (progn$ (?z ?v) (assert (step ?z)) (assert (never))) ?f))
