;; A replacement keeps the method's index and its place in the dispatch order.
;; Its parameters may have other names.
;; Level: interaction
;; Covers: defmethod, method redefinition, parameter queries, call-next-method
(defmethod g ((?x INTEGER)) (str-cat "old-int " ?x))
(defmethod g ((?x NUMBER)) (str-cat "num " ?x))
(defmethod g ((?x INTEGER (> ?x 10))) (str-cat "old-big " ?x))
(defmethod g ((?n INTEGER)) (str-cat "new-int " ?n "/" (call-next-method)))
(defmethod g ((?n INTEGER (> ?n 10))) (str-cat "new-big " ?n "/" (call-next-method)))
(defmethod g ((?x INTEGER) $?rest) (str-cat "old-rest " (length$ ?rest)))
(defmethod g ((?a INTEGER) $?b) (str-cat "new-rest " (length$ ?b)))
(defrule r =>
  (printout t (g 1) crlf (g 11) crlf (g 1.5) crlf (g 1 a b) crlf)
  (printout t (call-specific-method g 1 1) crlf)
  (printout t (call-specific-method g 3 12) crlf)
  (printout t (call-specific-method g 4 1 2) crlf))
