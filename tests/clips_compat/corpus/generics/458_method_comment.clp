;; A comment string may follow a method's name, or its index.
;; Level: basic
;; Covers: defmethod, comment, explicit-index
(defgeneric g "generic comment")
(defmethod g "method comment" ((?x INTEGER)) 1)
(defmethod g 5 "method comment" ((?x FLOAT)) 2)
(defrule r => (printout t (g 1) " " (g 1.0) " " (call-specific-method g 5 1.0) crlf))
