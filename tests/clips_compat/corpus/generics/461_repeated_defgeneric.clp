;; Declaring a generic again keeps its methods.
;; Level: basic
;; Covers: defgeneric
(defgeneric g)
(defgeneric g)
(defmethod g ((?x INTEGER)) one)
(defgeneric g "again")
(defrule r => (printout t (g 1) crlf))
