; Two facts from initializers block a negation, and one of them is retracted. CLIPS
; activates the rules that start with the negation after the initializers although the
; other fact still blocks it.
(defglobal ?*first* = (assert (stop 1)) ?*second* = (assert (stop 2)) ?*rest* = (retract ?*first*))
(defrule leading (not (stop ?)) => (printout t "leading" crlf))
(defrule group (not (and (stop ?x) (stop ?x))) => (printout t "group" crlf))
(defrule tested (not (stop ?)) (test (> 2 1)) => (printout t "tested" crlf))
(defrule later (initial-fact) (not (stop ?)) => (printout t "never" crlf))
(defrule blocked (stop ?x) => (printout t "stop " ?x crlf))
