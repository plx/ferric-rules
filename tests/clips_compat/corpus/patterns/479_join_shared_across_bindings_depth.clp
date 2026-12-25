(deftemplate t (slot a) (slot b))
(defrule r0 (t (a ?x)) (item) => (printout t "r0 " ?x crlf))
(defrule r2 (t (a ?x) (b ?y)) (item) => (printout t "r2 " ?x crlf))
(deffacts d (t (a 1) (b 2)) (t (a 2) (b 2)) (t (a 3) (b 2)) (item))
