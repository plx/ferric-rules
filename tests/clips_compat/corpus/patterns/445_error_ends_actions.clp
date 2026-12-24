; An error in a condition ends the actions that led to it and the run. The fact
; stays, and the next run goes on.
(defrule asserts (go 1) => (printout t "before" crlf) (assert (item b)) (printout t "after" crlf))
(defrule second (go 2) => (printout t "second" crlf))
(defrule retracts (go 3) ?f <- (hold) => (retract ?f) (printout t "after retract" crlf))
(defrule modifies (go 4) ?f <- (item b) => (retract ?f) (assert (item c)) (assert (item 7)))
(defrule tested (item ?x) (test (> ?x 0)) => (printout t "tested " ?x crlf))
(defrule released (not (hold)) (item ?x) (test (> ?x 5)) => (printout t "released " ?x crlf))
(defrule seen (item ?x) => (printout t "seen " ?x crlf))
