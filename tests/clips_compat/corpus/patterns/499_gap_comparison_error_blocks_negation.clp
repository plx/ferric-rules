; An error in a comparison with an earlier pattern is a match for a negated pattern only.
(deftemplate item (slot name) (slot price))
(deffacts d (limit 3) (item (name b) (price 3)) (item (name a)))
(defrule negated (declare (salience 5)) (limit ?l) (not (item (price ?p&:(<> ?p ?l)))) => (printout t "negated" crlf))
(defrule universal (declare (salience 4)) (limit ?l) (forall (limit ?) (item (price ?p&:(!= ?l ?p)))) => (printout t "universal " ?l crlf))
(defrule positive (declare (salience 3)) (limit ?l) (item (price ?p&:(<> ?p ?l))) => (printout t "positive" crlf))
(defrule existential (declare (salience 2)) (limit ?l) (exists (item (price ?p&:(<> ?p ?l)))) => (printout t "existential" crlf))
(defrule end => (printout t "end" crlf))
