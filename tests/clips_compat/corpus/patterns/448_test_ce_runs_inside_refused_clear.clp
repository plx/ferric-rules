(deftemplate item (slot v))
(defrule watch ?f <- (go ?x) (not (item (v ?x))) (test (progn (printout t "tested " ?x " at f-" (fact-index ?f) crlf) TRUE)) => (printout t "free " ?x crlf))
(defrule wipe (declare (salience -5)) => (printout t "clear" crlf) (clear) (printout t "cleared" crlf))
(deffacts d (item (v 1)) (item (v 2)) (go 1) (go 2))
