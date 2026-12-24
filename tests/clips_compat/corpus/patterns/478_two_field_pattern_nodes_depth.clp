(defrule A (r ?x 1) => (printout t "A" crlf))
(defrule B (r 1 ?y) => (printout t "B" crlf))
(defrule C (go) (r ?x 1) => (printout t "C" crlf))
(deffacts f (go) (r 1 1))
