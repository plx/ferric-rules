(deffacts seed (a 1))
(defrule show (a ?x) => (printout t ?x crlf))
