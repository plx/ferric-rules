; An error in any test of a negated pattern that reads an earlier pattern is a match.
(deffacts d (limit 3) (item a 1))
(defrule call (declare (salience 5)) (limit ?l) (not (item ?x&:(> (* ?x 2) ?l) ?)) => (printout t "call" crlf))
(defrule alternatives (declare (salience 4)) (limit ?l) (not (item ?x&:(> ?x ?l)|b ?)) => (printout t "alternatives" crlf))
(defrule complement (declare (salience 3)) (limit ?l) (not (item ?x&~:(> ?x ?l) ?)) => (printout t "complement" crlf))
(defrule group (declare (salience 2)) (limit ?l) (not (and (item ?x ?) (test (> ?x ?l)))) => (printout t "group" crlf))
(defrule equality (declare (salience 1)) (limit ?l) (not (item ?x&:(> ?x ?l) ?y&:(eq ?y ?l))) => (printout t "equality" crlf))
(defrule end => (printout t "end" crlf))
