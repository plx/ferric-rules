; The tests of a pattern run in order up to the first error, but only for a fact
; with the right number of fields.
(deffunction say (?n) (printout t "test " ?n crlf) TRUE)
(defrule first (u ?x&:(say 1)&:(> ?x 1)&:(say 2) ?y&:(say 3)) => (printout t "first" crlf))
(defrule second (v ?x&:(say 4) ?y&:(say 5)&:(> ?y 1)&:(say 6)) => (printout t "second" crlf))
(defrule constant (w ?x&:(say 7)&~b ?y&:(> ?y 1)) => (printout t "constant" crlf))
(defrule longer (u ?x&:(say 8) ? ?) => (printout t "longer" crlf))
(defrule any (u $?all) => (printout t "any " ?all crlf))
