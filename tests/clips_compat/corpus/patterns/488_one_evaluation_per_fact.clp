; One evaluation for each fact, for all partial matches and for all rules that
; have the constraint in the same place. The number of fields comes first.
(deffunction check (?x) (printout t "check " ?x crlf) (neq ?x 2))
(defrule one (go ?n) (b ?x&:(check ?x) 1) => (printout t "one " ?n " " ?x crlf))
(defrule two (go ?n) (b ?y&:(check ?y) 2) => (printout t "two " ?n " " ?y crlf))
(defrule not-one (go ?n) (not (b ?z&:(check ?z) 1)) => (printout t "not one " ?n crlf))
(defrule longer (b ?x&:(check ?x) ? ?) => (printout t "longer" crlf))
(deffacts d (b 1 1) (go 1) (go 2) (b 2 1) (go 3) (b 3 2) (b 4))
(defrule z (declare (salience -10)) => (printout t "done" crlf))
