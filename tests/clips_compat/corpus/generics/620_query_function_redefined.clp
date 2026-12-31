;; A method query calls a deffunction that is redefined with another number of
;; parameters, and then back.
(deffunction above (?n) (> ?n 2))
(defmethod size ((?x INTEGER (above ?x))) big)
(defmethod size (?x) other)
(deffunction above (?n ?limit) (> ?n ?limit))
(defrule show => (printout t (above 3 1) crlf))
