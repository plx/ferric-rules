; In a condition the same error rejects the match. CLIPS also halts the rule
; whose assertion caused it, after that rule's last action.
(defrule feed => (printout t "feed" crlf) (assert (n 3)))
(defrule looped (n ?x) (test (progn$ ?x TRUE)) => (printout t "looped" crlf))
(defrule fields (n $?x) (test (progn$ (?v ?x) TRUE)) => (printout t "fields" crlf))
