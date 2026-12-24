; A reset draws for the defglobals, then for the rules that need no fact, then for the deffacts.
(defglobal ?*first* = (random 1 1000))
(defrule show (last ?y) => (printout t ?*first* " " ?y " " (random 1 1000) crlf))
(defrule empty => )
(defrule negated (not (none)) => )
(deffacts facts (p (random 1 1000)) (last (random 1 1000)))
(defrule fact (p ?x) => (printout t "p " ?x crlf))
