(defrule A (r 1) => (printout t "A" crlf))
(defrule B (r ?y) => (printout t "B" crlf))
(defrule C (go) (r 1) => (printout t "C" crlf))
(deffacts f (go) (r 1))
